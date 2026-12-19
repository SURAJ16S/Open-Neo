//! Spoken PC commands that run without the model: several steps in one sentence, erasing text,
//! keys, window states, opening websites, and clicking by position or number.
//!
//! Everything here must be certain. A phrase that only might be a command returns `None` and the
//! model decides.

use serde_json::{Value, json};

use crate::intent::{Intent, clean, fix_heard, parse_one};

type Step = (&'static str, Value);

fn one(name: &'static str, args: Value) -> Option<Intent> {
    Some(Intent::Tool { name, args })
}

// ---------------------------------------------------------------- several steps

/// Words a new step can start with. "and" before anything else belongs to the sentence.
pub(crate) const STEP_VERBS: &[&str] = &[
    "open",
    "launch",
    "start",
    "click",
    "press",
    "hit",
    "tap",
    "type",
    "write",
    "erase",
    "delete",
    "clear",
    "remove",
    "scroll",
    "maximize",
    "maximise",
    "minimize",
    "minimise",
    "restore",
    "close",
    "switch",
    "search",
    "go",
    "play",
    "pause",
    "mute",
    "copy",
    "paste",
    "select",
    "snap",
    "run",
    "show",
    "double",
    "right",
    "choose",
    "refresh",
    "reload",
    "put",
    "make",
    "insert",
    "replace",
    "underline",
    "capitalize",
    "capitalise",
    "save",
    "undo",
    "change",
    "move",
    "highlight",
    "bold",
    "add",
    "set",
    "wake",
    "turn",
    "quit",
    "exit",
    "watch",
    "listen",
    "find",
    "increase",
    "decrease",
    "reduce",
    "lower",
    "raise",
    "resume",
    "unmute",
    "skip",
];
const JOINERS: &[&str] = &[
    " and then ",
    ", and ",
    ", then ",
    " then ",
    " and ",
    ", ",
    ". ",
];

/// Cut "open terminal and type ipconfig and click enter" before each new verb.
fn split(text: &str) -> Vec<String> {
    let low = text.to_ascii_lowercase(); // same byte positions as `text`
    let (mut parts, mut from, mut i) = (Vec::new(), 0, 0);
    while i < low.len() {
        let cut = low.is_char_boundary(i).then(|| {
            JOINERS.iter().find(|j| {
                low[i..].starts_with(**j)
                    && low[i + j.len()..]
                        .split(|c: char| !c.is_ascii_alphabetic())
                        .next()
                        .is_some_and(|w| STEP_VERBS.contains(&w))
            })
        });
        if let Some(Some(j)) = cut {
            parts.push(text[from..i].trim().to_string());
            i += j.len();
            from = i;
        } else {
            i += 1;
        }
    }
    parts.push(text[from..].trim().to_string());
    parts.retain(|p| !p.is_empty());
    parts
}

/// Two or more commands in one sentence, only when every part is understood.
pub fn steps(utterance: &str) -> Option<Intent> {
    let text = utterance.trim().trim_end_matches(['.', '!', '?']);
    let parts = split(text);
    if !(2..=6).contains(&parts.len()) {
        return None;
    }
    let mut out: Vec<Step> = Vec::new();
    for p in &parts {
        // After "open Chrome", "search X" means in the browser, not an answer read aloud.
        let in_browser = out
            .iter()
            .any(|(n, a)| *n == "apps.open" && a["name"].as_str().is_some_and(is_browser));
        // After "open YouTube", "play X" and "search X" mean there.
        let in_youtube = out.last().is_some_and(|(n, a)| {
            *n == "web.open"
                && a["query"].is_null()
                && a["site"].as_str().is_some_and(|s| s.starts_with("youtube"))
        });
        // "search lofi on youtube and play it"
        if let Some(("web.open", a)) = out.last_mut()
            && a["site"] == "youtube"
            && !a["query"].is_null()
            && matches!(
                clean(p).as_str(),
                "play it"
                    | "play that"
                    | "play the first one"
                    | "play a video"
                    | "play the latest video"
                    | "play the latest one"
                    | "play the newest video"
                    | "play something"
                    | "play any video"
                    | "play one of the videos"
                    | "start a video"
                    | "play the first video"
                    | "play one"
                    | "play"
                    | "start it"
                    | "play the video"
                    | "click the first video"
                    | "open the first video"
            )
        {
            a["play"] = true.into();
            continue;
        }
        if in_youtube && let Some(a) = crate::ways::youtube(p, true) {
            *out.last_mut().expect("not empty") = ("web.open", a);
            continue;
        }
        let step = match in_browser.then(|| browser_search(&clean(p))).flatten() {
            Some(a) => ("web.open", a),
            None => match parse_one(p)? {
                Intent::Tool { name, args } => (name, args),
                _ => return None,
            },
        };
        merge(&mut out, step);
    }
    match out.len() {
        0 => None,
        1 => {
            let (name, args) = out.remove(0);
            one(name, args)
        }
        _ => Some(Intent::Steps(out)),
    }
}

/// Fold a step into the one before it when the pair is really a single action.
fn merge(out: &mut Vec<Step>, step: Step) {
    if let Some((last, args)) = out.last_mut() {
        // type + enter
        if step.0 == "input.keys"
            && step.1["keys"] == "enter"
            && matches!(*last, "input.type" | "app.type")
        {
            args["submit"] = true.into();
            return;
        }
        if *last == "apps.open" {
            let app = args["name"].as_str().unwrap_or("").to_string();
            // open notepad + type hello: one tool that waits for the window and checks the text
            if step.0 == "input.type"
                && let Some(known) = crate::intent::type_app(&app)
            {
                let text = step.1["text"].as_str().unwrap_or("");
                *out.last_mut().expect("not empty") = (
                    "app.type",
                    json!({ "app": known, "text": shell_text(known, text) }),
                );
                return;
            }
            // open notepad + write down hello: on the page that was just opened, not in Neo's notes
            if step.0 == "notes.add"
                && let Some(known) = crate::intent::type_app(&app)
                && !matches!(known, "cmd" | "powershell" | "terminal" | "calculator")
            {
                *out.last_mut().expect("not empty") =
                    ("app.type", json!({ "app": known, "text": step.1["text"] }));
                return;
            }
            // open calculator + add 5 and 6: they want to see it worked out there
            if step.0 == "calc.eval"
                && crate::intent::type_app(&app) == Some("calculator")
                && let Some(said) = step.1["said"].as_str()
                && said.starts_with(|c: char| c.is_ascii_digit())
                && !said.contains("percent")
            {
                *out.last_mut().expect("not empty") = (
                    "app.type",
                    json!({ "app": "calculator", "text": shell_text("calculator", said) }),
                );
                return;
            }
            // open chrome + open youtube.com: the address opens the browser itself
            if step.0 == "web.open" && is_browser(&app) {
                *out.last_mut().expect("not empty") = step;
                return;
            }
        }
    }
    out.push(step);
}

pub(crate) fn is_browser(app: &str) -> bool {
    matches!(
        app,
        "chrome" | "google chrome" | "browser" | "the browser" | "edge" | "microsoft edge"
    )
}

/// "ipconfig command" said for a shell means "ipconfig".
pub(crate) fn shell_text(app: &str, text: &str) -> String {
    let t = text.trim();
    let low = t.to_ascii_lowercase();
    if matches!(app, "cmd" | "powershell" | "terminal") {
        for tail in [" command", " the command"] {
            if low.ends_with(tail) && t.len() > tail.len() {
                return t[..t.len() - tail.len()].trim().to_string();
            }
        }
        if let Some(i) = low.find("command ").filter(|i| *i == 0 || *i == 4)
            && (i == 0 || low.starts_with("the "))
        {
            return t[i + "command ".len()..].trim().to_string();
        }
    }
    t.to_string()
}

/// The same for plain "type ipconfig command" when the app wasn't named.
pub(crate) fn maybe_shell_text(text: &str) -> String {
    if is_shell_command(text) {
        shell_text("terminal", text)
    } else {
        text.trim().to_string()
    }
}

pub(crate) fn is_shell_command(text: &str) -> bool {
    const COMMANDS: &[&str] = &[
        "ipconfig",
        "dir",
        "ls",
        "cls",
        "clear",
        "ping",
        "whoami",
        "hostname",
        "systeminfo",
        "tasklist",
        "netstat",
        "nslookup",
        "tracert",
        "git",
        "python",
        "node",
        "npm",
        "pip",
        "cargo",
        "tree",
        "cd",
        "echo",
        "ver",
    ];
    let first = text.split_whitespace().next().unwrap_or("");
    COMMANDS.contains(&first.to_ascii_lowercase().as_str())
}

// ---------------------------------------------------------------- numbers

/// "2", "two", "second", "2nd", "last" (-1).
pub(crate) fn ordinal(w: &str) -> Option<i64> {
    const WORDS: &[(&str, i64)] = &[
        ("first", 1),
        ("second", 2),
        ("third", 3),
        ("fourth", 4),
        ("fifth", 5),
        ("sixth", 6),
        ("seventh", 7),
        ("eighth", 8),
        ("ninth", 9),
        ("tenth", 10),
        ("last", -1),
    ];
    if let Some((_, n)) = WORDS.iter().find(|(s, _)| *s == w) {
        return Some(*n);
    }
    ["st", "nd", "rd", "th"]
        .iter()
        .find_map(|s| w.strip_suffix(s))
        .and_then(|d| d.parse().ok())
        .filter(|n| (1..=99).contains(n))
}

pub(crate) fn number(w: &str) -> Option<i64> {
    const WORDS: &[&str] = &[
        "zero",
        "one",
        "two",
        "three",
        "four",
        "five",
        "six",
        "seven",
        "eight",
        "nine",
        "ten",
        "eleven",
        "twelve",
        "thirteen",
        "fourteen",
        "fifteen",
        "sixteen",
        "seventeen",
        "eighteen",
        "nineteen",
    ];
    const TENS: &[&str] = &[
        "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
    ];
    let w = w.trim();
    if let Ok(n) = w.parse::<i64>() {
        return (1..=200).contains(&n).then_some(n);
    }
    if let Some(n) = WORDS.iter().position(|x| *x == w) {
        return Some(n as i64);
    }
    let (t, rest) = w.split_once([' ', '-']).unwrap_or((w, ""));
    let tens = TENS.iter().position(|x| *x == t)? as i64 * 10 + 20;
    match rest {
        "" => Some(tens),
        r => WORDS[1..10]
            .iter()
            .position(|x| *x == r)
            .map(|n| tens + n as i64 + 1),
    }
}

/// "twice", "three times", "5 times".
pub(crate) fn times(s: &str) -> Option<i64> {
    match s.trim() {
        "once" => Some(1),
        "twice" => Some(2),
        "thrice" => Some(3),
        t => number(
            t.strip_suffix(" times")
                .or_else(|| t.strip_suffix(" time"))?,
        ),
    }
}

// ---------------------------------------------------------------- erase

const ERASE_VERBS: &[&str] = &[
    "erase ",
    "delete ",
    "remove ",
    "clear ",
    "wipe ",
    "rub out ",
    "backspace ",
    "scratch ",
];

/// "erase that", "delete the last three words", "clear everything", "erase the word hello",
/// "replace cat with dog".
pub fn erase(u: &str, original: &str) -> Option<Intent> {
    let go = |args: Value| one("input.erase", args);
    if let Some(r) = u.strip_prefix("replace ")
        && let Some((a, _)) = r.split_once(" with ")
    {
        let a = a.trim_start_matches("the word ").trim();
        // Keep the capitals the user's words came with.
        let low = original.to_ascii_lowercase();
        let i = low.find(" with ")? + " with ".len();
        let b = original.get(i..)?.trim().trim_end_matches(['.', '!']);
        let b = &crate::editing::spoken(b);
        let words = |s: &str| (1..=8).contains(&s.split_whitespace().count());
        return (words(a) && words(b))
            .then_some(())
            .and_then(|_| go(json!({ "what": "text", "text": a, "with": b })));
    }
    if matches!(u, "erase" | "backspace" | "scratch that") {
        return go(if u == "backspace" {
            json!({ "what": "character", "count": 1 })
        } else {
            json!({ "what": "typed" })
        });
    }
    let verb = ERASE_VERBS.iter().find(|v| u.starts_with(**v))?;
    let rest = u[verb.len()..].trim();
    if *verb == "backspace " {
        let n = times(rest).or_else(|| number(rest))?;
        return go(json!({ "what": "character", "count": n }));
    }
    let o = rest
        .trim_start_matches("all the ")
        .trim_start_matches("all of the ")
        .trim_start_matches("the ")
        .trim_start_matches("my ");
    match o {
        "that"
        | "this"
        | "it"
        | "what you typed"
        | "what i typed"
        | "what you wrote"
        | "what you just typed"
        | "what i said"
        | "text you typed"
        | "text you just typed" => {
            return go(json!({ "what": "typed" }));
        }
        "line" | "this line" | "current line" | "whole line" | "last line" | "command"
        | "entire line" => return go(json!({ "what": "line" })),
        "everything" | "all" | "all of it" | "it all" | "text" | "all text" | "whole text"
        | "words" | "text box" | "search box" | "search bar" | "search" | "box" | "field"
        | "input" | "whole thing" | "everything here" | "typed text" | "written text" => {
            return go(json!({ "what": "all" }));
        }
        _ => {}
    }
    // "last word", "last three words", "two letters", "a word"
    let mut w: Vec<&str> = o.split_whitespace().collect();
    if matches!(w.first(), Some(&"last" | &"previous" | &"final")) {
        w.remove(0);
    }
    if let Some(unit) = w.last().and_then(|x| match *x {
        "word" | "words" => Some("word"),
        "letter" | "letters" | "character" | "characters" => Some("character"),
        _ => None,
    }) {
        let count = match &w[..w.len() - 1] {
            [] | ["a"] | ["one"] => Some(1),
            ["couple", "of"] | ["a", "couple", "of"] => Some(2),
            ["few"] | ["a", "few"] => Some(3),
            n => number(&n.join(" ")),
        };
        if let Some(n) = count {
            return go(json!({ "what": unit, "count": n }));
        }
    }
    // "erase the word hello"; a bare "erase hello" only for the verb that can't mean a file.
    let text = ["word ", "words ", "text ", "letters "]
        .iter()
        .find_map(|p| o.strip_prefix(p))
        .or_else(|| {
            let about_things = [
                "file", "folder", "app", "tab", "history", "reminder", "note", "timer",
            ]
            .iter()
            .any(|t| o.split_whitespace().any(|x| x.trim_end_matches('s') == *t));
            (matches!(*verb, "erase " | "rub out ") && !about_things).then_some(o)
        })?
        .trim();
    (1..=8)
        .contains(&text.split_whitespace().count())
        .then_some(())
        .and_then(|_| go(json!({ "what": "text", "text": text })))
}

// ---------------------------------------------------------------- keys

/// "click enter", "hit the escape key", "press tab three times", "select all", "new tab".
pub fn keys(u: &str) -> Option<Intent> {
    let go = |k: &str| one("input.keys", json!({ "keys": k }));
    let shortcut = match u {
        "enter" | "click enter button" => "enter",
        "select all" | "select everything" | "select all the text" | "select all text" => "ctrl+a",
        "copy"
        | "copy this"
        | "copy it"
        | "copy the selection"
        | "copy the text"
        | "copy selected text"
        | "copy the selected text" => "ctrl+c",
        "paste" | "paste it" | "paste that" | "paste here" | "paste it here" | "paste the text" => {
            "ctrl+v"
        }
        "cut" | "cut this" | "cut it" | "cut the selection" => "ctrl+x",
        "save" | "save it" | "save this" | "save the file" | "save this file"
        | "save the document" => "ctrl+s",
        "redo" | "redo that" => "ctrl+y",
        "undo typing" | "undo the typing" | "undo in this app" | "undo the text" => "ctrl+z",
        "new tab" | "open a new tab" | "open new tab" => "ctrl+t",
        "close tab" | "close this tab" | "close the tab" | "close the current tab" => "ctrl+w",
        "next tab" | "switch tab" | "switch to the next tab" | "go to the next tab" => "ctrl+tab",
        "previous tab" | "last tab" | "go to the previous tab" | "switch to the previous tab" => {
            "ctrl+shift+tab"
        }
        "reopen the tab"
        | "reopen closed tab"
        | "reopen the closed tab"
        | "open the last closed tab" => "ctrl+shift+t",
        "refresh" | "reload" | "refresh the page" | "reload the page" | "refresh this page"
        | "reload this page" | "refresh page" => "f5",
        "zoom in" => "ctrl+plus",
        "zoom out" => "ctrl+minus",
        "reset zoom" | "reset the zoom" => "ctrl+0",
        "full screen" | "go full screen" | "enter full screen" | "exit full screen"
        | "leave full screen" => "f11",
        "scroll to the top" | "go to the top" | "top of the page" => "ctrl+home",
        "scroll to the bottom"
        | "go to the bottom"
        | "bottom of the page"
        | "scroll to the end" => "ctrl+end",
        _ => "",
    };
    if !shortcut.is_empty() {
        return go(shortcut);
    }
    let (verb, rest) = [
        "press the ",
        "press ",
        "hit the ",
        "hit ",
        "click on ",
        "click the ",
        "click ",
        "tap ",
        "push ",
    ]
    .iter()
    .find_map(|v| Some((v.trim(), u.strip_prefix(v)?.trim())))?;
    // "... three times"
    let mut name = rest.to_string();
    let mut count = 1;
    let words: Vec<&str> = rest.split_whitespace().collect();
    for n in [1usize, 2, 3] {
        if words.len() > n
            && let Some(c) = times(&words[words.len() - n..].join(" "))
        {
            count = c.clamp(1, 50);
            name = words[..words.len() - n].join(" ");
        }
    }
    let named_key = name.ends_with(" key");
    let name = name
        .trim_end_matches(" key")
        .trim_end_matches(" button")
        .trim_end_matches(" arrow")
        .trim_start_matches("arrow ")
        .trim();
    let pressing = !verb.starts_with("click") && !verb.starts_with("tap");
    let key = match name {
        "enter" | "return" => "enter",
        "escape" | "esc" => "esc",
        "tab" if pressing || named_key => "tab",
        "space" | "space bar" | "spacebar" => "space",
        "backspace" | "back space" => "backspace",
        // These are also ordinary button names, so a click on them stays a click.
        "delete" | "del" if pressing || named_key => "delete",
        "up" | "down" | "left" | "right" | "home" | "end" if pressing || named_key => name,
        "page up" if pressing => "pageup",
        "page down" if pressing => "pagedown",
        f if f.len() <= 3
            && f.starts_with('f')
            && f[1..].parse::<u8>().is_ok_and(|n| (1..=12).contains(&n)) =>
        {
            f
        }
        _ => return None,
    };
    go(&vec![key; count as usize].join(" "))
}

// ---------------------------------------------------------------- windows

/// What a window command is aimed at: `Some("")` the one in front, `None` not a window phrase.
fn window_target(s: &str) -> Option<String> {
    let s = s
        .trim()
        .trim_start_matches("the ")
        .trim_start_matches("my ")
        .trim();
    match s {
        "" | "it" | "this" | "that" | "window" | "screen" | "this window" | "that window"
        | "current window" | "active window" | "this app" | "app" | "tab" | "page"
        | "window back" | "it back" => return Some(String::new()),
        _ => {}
    }
    let s = s
        .trim_end_matches(" window")
        .trim_end_matches(" app")
        .trim();
    // "minimize everything" has its own rule.
    if matches!(
        s,
        "everything" | "all" | "all windows" | "windows" | "them" | "both"
    ) {
        return None;
    }
    // Short names only; "minimize the risk of failure" is not about a window.
    (s.split_whitespace().count() <= 3 && !s.contains(" of ")).then(|| s.to_string())
}

/// "maximise chrome", "minimize this", "bring it back", "switch window", "put Chrome on the left".
pub fn window(u: &str) -> Option<Intent> {
    let ctl = |action: &str, target: String| {
        one(
            "window.control",
            if target.is_empty() {
                json!({ "action": action })
            } else {
                json!({ "action": action, "target": target })
            },
        )
    };
    match u {
        "switch window"
        | "switch windows"
        | "next window"
        | "previous window"
        | "last window"
        | "switch to the other window"
        | "other window"
        | "go to the previous window"
        | "switch to the previous window"
        | "switch to the last window"
        | "switch back" => {
            return ctl("next", String::new());
        }
        "restore everything"
        | "restore all"
        | "restore all windows"
        | "bring everything back"
        | "bring all windows back"
        | "bring back all windows"
        | "maximize all windows"
        | "maximise all windows"
        | "unminimize everything" => return ctl("restore_all", String::new()),
        "minimize" | "minimise" => return ctl("minimize", String::new()),
        "maximize" | "maximise" => return ctl("maximize", String::new()),
        "restore" | "bring it back" | "bring back the window" | "bring the window back" => {
            return ctl("restore", String::new());
        }
        _ => {}
    }
    for p in [
        "minimize everything except ",
        "minimise everything except ",
        "minimize everything but ",
        "minimise everything but ",
        "minimize all except ",
        "minimise all except ",
        "minimize all but ",
        "minimise all but ",
        "minimize all windows except ",
        "minimise all windows except ",
        "hide everything except ",
        "hide everything but ",
    ] {
        if let Some(t) = u.strip_prefix(p).and_then(window_target) {
            return ctl("minimize_others", t);
        }
    }
    // Both spellings, and what the recognizer makes of them.
    for (verbs, action) in [
        (
            [
                "minimize ",
                "minimise ",
                "minimized ",
                "minimised ",
                "mini mize ",
                "hide ",
            ]
            .as_slice(),
            "minimize",
        ),
        (
            &[
                "maximize ",
                "maximise ",
                "maximized ",
                "maximised ",
                "enlarge ",
                "expand the window ",
            ],
            "maximize",
        ),
        (
            &[
                "restore ",
                "unminimize ",
                "unminimise ",
                "bring back ",
                "un minimize ",
            ],
            "restore",
        ),
        (
            &[
                "switch to ",
                "switch over to ",
                "focus on ",
                "focus ",
                "jump to ",
            ],
            "focus",
        ),
    ] {
        for v in verbs {
            if let Some(rest) = u.strip_prefix(v)
                && let Some(t) = window_target(rest)
            {
                let known = t.is_empty() || neo_skills::builtin::system::resolve_app(&t).is_some();
                // "restore my backup", "switch to dark mode", "focus on my work": not windows.
                if *v == "hide " && !known {
                    return None;
                }
                if action == "focus" && (t.is_empty() || !known) || action == "restore" && !known {
                    return None;
                }
                return ctl(action, t);
            }
        }
    }
    if let Some(t) = u
        .strip_prefix("make ")
        .and_then(|r| {
            ["full screen", "fullscreen", "bigger", "maximized"]
                .iter()
                .find_map(|s| r.strip_suffix(s))
        })
        .and_then(window_target)
        .filter(|t| t.is_empty() || neo_skills::builtin::system::resolve_app(t).is_some())
    {
        return ctl("maximize", t);
    }
    // "put chrome and notepad side by side"
    if let Some(r) = u.strip_suffix(" side by side").and_then(|r| {
        ["put ", "show ", "place ", "open ", "arrange "]
            .iter()
            .find_map(|p| r.strip_prefix(p))
    }) && let Some((a, b)) = r.split_once(" and ")
        && let (Some(a), Some(b)) = (window_target(a), window_target(b))
        && !a.is_empty()
        && !b.is_empty()
    {
        return Some(Intent::Steps(vec![
            ("window.arrange", json!({ "how": "left", "target": a })),
            ("window.arrange", json!({ "how": "right", "target": b })),
        ]));
    }
    // "snap chrome to the left", "move this window to the right half"
    let r = ["snap ", "put ", "move ", "place ", "dock "]
        .iter()
        .find_map(|p| u.strip_prefix(p))?;
    for (tail, how) in [
        ("left", "left"),
        ("right", "right"),
        ("top", "top"),
        ("bottom", "bottom"),
        ("center", "center"),
        ("centre", "center"),
        ("middle", "center"),
    ] {
        for lead in [" to the ", " on the ", " in the ", " to ", " "] {
            for end in [
                "",
                " side",
                " half",
                " of the screen",
                " side of the screen",
                " half of the screen",
            ] {
                if let Some(t) = r
                    .strip_suffix(&format!("{lead}{tail}{end}"))
                    .and_then(window_target)
                    && (t.is_empty() || neo_skills::builtin::system::resolve_app(&t).is_some())
                {
                    return one(
                        "window.arrange",
                        if t.is_empty() {
                            json!({ "how": how })
                        } else {
                            json!({ "how": how, "target": t })
                        },
                    );
                }
            }
        }
    }
    None
}

// ---------------------------------------------------------------- opening

/// "open a new terminal", "open another chrome window", "open youtube", "go to github.com".
pub fn open(u: &str) -> Option<Intent> {
    if let Some(a) = site_search(u) {
        return one("web.open", a);
    }
    let rest = [
        "open up ",
        "open ",
        "launch ",
        "start ",
        "go to ",
        "visit ",
        "browse to ",
        "take me to ",
    ]
    .iter()
    .find_map(|v| u.strip_prefix(v))?
    .trim();
    if let Some(app) = ["a new ", "new ", "another "]
        .iter()
        .find_map(|p| rest.strip_prefix(p))
        .map(|a| a.trim_end_matches(" window"))
        && neo_skills::builtin::system::resolve_app(app).is_some()
    {
        return one("apps.open", json!({ "name": app, "new": true }));
    }
    let site = rest
        .trim_end_matches(" in chrome")
        .trim_end_matches(" in the browser")
        .trim_end_matches(" in browser")
        .trim_end_matches(" website")
        .trim_start_matches("the ");
    if neo_skills::builtin::web::known_site(site).is_some() {
        return one("web.open", json!({ "site": site }));
    }
    let app = rest
        .trim_start_matches("the ")
        .trim_end_matches(" app")
        .trim_end_matches(" application");
    (!u.starts_with("go to ")
        && app != rest
        && neo_skills::builtin::system::resolve_app(rest).is_none()
        && neo_skills::builtin::system::resolve_app(app).is_some())
    .then(|| json!({ "name": app }))
    .and_then(|a| one("apps.open", a))
}

/// "search youtube for cats", "search cats on youtube", "search youtube.com".
fn site_search(u: &str) -> Option<Value> {
    if u.starts_with("play ") {
        return crate::ways::youtube(u, false).filter(|_| u.contains("youtube"));
    }
    let q = u
        .strip_prefix("search for ")
        .or_else(|| u.strip_prefix("search "))
        .or_else(|| u.strip_prefix("look for "))?;
    for site in [
        "youtube",
        "google maps",
        "amazon",
        "wikipedia",
        "github",
        "reddit",
    ] {
        if let Some(q) = q
            .strip_suffix(site)
            .and_then(|q| q.strip_suffix(" on ").or_else(|| q.strip_suffix(" in ")))
            .or_else(|| q.strip_prefix(site).and_then(|q| q.strip_prefix(" for ")))
        {
            return Some(json!({ "site": site, "query": q.trim() }));
        }
    }
    for browser in [
        " in chrome",
        " in the browser",
        " in browser",
        " on chrome",
        " in edge",
    ] {
        if let Some(q) = q.strip_suffix(browser) {
            return Some(target_of(q));
        }
    }
    q.contains('.')
        .then(|| neo_skills::builtin::web::known_site(q))
        .flatten()
        .map(|_| json!({ "site": q }))
}

/// "search youtube.com" / "search for cats" / "go to gmail" right after opening a browser.
fn browser_search(u: &str) -> Option<Value> {
    if let Some(a) = site_search(u) {
        return Some(a);
    }
    let q = [
        "search for ",
        "search ",
        "google ",
        "look up ",
        "go to ",
        "open ",
        "type ",
    ]
    .iter()
    .find_map(|p| u.strip_prefix(p))?
    .trim();
    let typed_or_opened =
        u.starts_with("go to ") || u.starts_with("open ") || u.starts_with("type ");
    if typed_or_opened && neo_skills::builtin::web::known_site(q).is_none() {
        return None;
    }
    (!q.is_empty()).then(|| target_of(q))
}

fn target_of(q: &str) -> Value {
    if neo_skills::builtin::web::known_site(q).is_some() {
        json!({ "site": q })
    } else {
        json!({ "query": q })
    }
}

// ---------------------------------------------------------------- clicking by position

/// "show numbers", "click 5", "click the second video", "open the third link".
pub fn click_nth(u: &str) -> Option<Intent> {
    let u = [
        " on this page",
        " on the page",
        " on the screen",
        " here",
        " in the list",
    ]
    .iter()
    .fold(u, |u, t| u.strip_suffix(t).unwrap_or(u));
    match u {
        "show numbers"
        | "show the numbers"
        | "show labels"
        | "show number labels"
        | "number everything"
        | "number the buttons"
        | "show click numbers"
        | "show me the numbers" => {
            return one("ui.numbers", json!({ "action": "show" }));
        }
        "hide numbers" | "hide the numbers" | "hide labels" | "remove the numbers"
        | "clear the numbers" | "remove numbers" | "clear numbers" => {
            return one("ui.numbers", json!({ "action": "hide" }));
        }
        _ => {}
    }
    let (verb, rest) = [
        "click on ",
        "click ",
        "press ",
        "tap on ",
        "tap ",
        "open ",
        "play ",
        "select ",
        "choose ",
        "pick ",
    ]
    .iter()
    .find_map(|v| Some((v.trim(), u.strip_prefix(v)?.trim())))?;
    let rest = rest.trim_start_matches("the ");
    let clicking = matches!(
        verb,
        "click on" | "click" | "press" | "tap on" | "tap" | "select" | "choose" | "pick"
    );
    if clicking {
        let spoken = rest.strip_prefix("number ");
        // A lone "click one" is more often "that one" than label 1, so words need "number".
        let n = match spoken {
            Some(s) => number(s),
            None => rest.parse::<i64>().ok().filter(|n| (1..=200).contains(n)),
        };
        if let Some(n) = n {
            return one("ui.click", json!({ "number": n }));
        }
    }
    // "second video", "6th link", "video number 3"; "6 to link" is how "sixth link" gets heard.
    let w: Vec<&str> = rest.split_whitespace().collect();
    let (nth, kind) = match w.as_slice() {
        [n, k] => (ordinal(n)?, *k),
        [k, "number", n] => (number(n)?, *k),
        [n, "to" | "th", k] if n.parse::<i64>().is_ok() => (n.parse().ok()?, *k),
        [n, "search", "result"] | [n, "search", "results"] => (ordinal(n)?, "result"),
        _ => return None,
    };
    let kind = match kind.trim_end_matches('s') {
        "video" | "thumbnail" => "video",
        "link" => "link",
        "result" => "result",
        "button" => "button",
        "tab" => "tab",
        "checkbox" => "checkbox",
        "box" | "field" => "box",
        "item" | "file" | "folder" | "row" | "email" | "message" | "song" | "one" => "item",
        "option" => "option",
        _ => return None,
    };
    one("ui.click", json!({ "nth": nth, "kind": kind }))
}

/// "what app is this", "what can I click here".
pub fn look(u: &str) -> Option<Intent> {
    match u {
        "what app is this"
        | "which app is this"
        | "what window is this"
        | "which window is this"
        | "what is the active window"
        | "which app is open in front" => one("window.locate", json!({})),
        "what can i click" | "what can i click here" | "what can i click on" => {
            one("ui.numbers", json!({ "action": "show" }))
        }
        _ => None,
    }
}

/// "on the terminal, type ipconfig" → "type ipconfig in terminal", which the typing rules know.
pub fn app_first(text: &str) -> Option<String> {
    let t = fix_heard(text);
    let low = t.to_ascii_lowercase();
    let at = ["in the ", "on the ", "in ", "on "]
        .iter()
        .find_map(|p| low.starts_with(p).then_some(p.len()))?;
    let i = [", type ", " type ", ", write ", " write "]
        .iter()
        .find_map(|v| Some((low.find(v)?, v.len())))?;
    let app = low.get(at..i.0)?.trim();
    crate::intent::type_app(app)?;
    Some(format!(
        "type {} in {app}",
        t[i.0 + i.1..].trim().trim_end_matches(['.', '!'])
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::intent::parse;

    fn tool(u: &str) -> (&'static str, Value) {
        match parse(u) {
            Some(Intent::Tool { name, args }) => (name, args),
            other => panic!("{u:?} -> {other:?}"),
        }
    }
    fn seq(u: &str) -> Vec<Step> {
        match parse(u) {
            Some(Intent::Steps(s)) => s,
            other => panic!("{u:?} -> {other:?}"),
        }
    }

    /// Word for word from the user's heard.log, where each of these went wrong.
    #[test]
    fn sentences_that_failed_in_real_use() {
        let run = json!({"app": "terminal", "text": "ipconfig", "submit": true});
        assert_eq!(
            tool("Open terminal and type ipconfig command and click enter."),
            ("app.type", run)
        );
        assert_eq!(
            tool("On the terminal, type ipconfig command"),
            ("app.type", json!({"app": "terminal", "text": "ipconfig"}))
        );
        assert_eq!(
            tool("Type ipconfig command and click enter."),
            ("input.type", json!({"text": "ipconfig", "submit": true}))
        );
        assert_eq!(
            tool("Open a new terminal."),
            ("apps.open", json!({"name": "terminal", "new": true}))
        );
        assert_eq!(
            tool("Open Chrome and search youtube.com."),
            ("web.open", json!({"site": "youtube.com"}))
        );
        assert_eq!(
            tool("Click enter."),
            ("input.keys", json!({"keys": "enter"}))
        );
        assert_eq!(
            tool("Click 6 to link."),
            ("ui.click", json!({"nth": 6, "kind": "link"}))
        );
        let s = seq("Erase command and click Enter");
        assert_eq!(s[0], ("input.erase", json!({"what": "line"})));
        assert_eq!(s[1], ("input.keys", json!({"keys": "enter"})));
    }

    #[test]
    fn erasing() {
        for (u, want) in [
            ("erase that", json!({"what": "typed"})),
            ("Delete the last word.", json!({"what": "word", "count": 1})),
            (
                "erase the last three words",
                json!({"what": "word", "count": 3}),
            ),
            ("delete 2 letters", json!({"what": "character", "count": 2})),
            ("clear everything", json!({"what": "all"})),
            ("clear the search box", json!({"what": "all"})),
            ("erase this line", json!({"what": "line"})),
            (
                "erase the word hello",
                json!({"what": "text", "text": "hello"}),
            ),
            (
                "delete the word good morning",
                json!({"what": "text", "text": "good morning"}),
            ),
            (
                "backspace five times",
                json!({"what": "character", "count": 5}),
            ),
            (
                "replace cat with Big Dog",
                json!({"what": "text", "text": "cat", "with": "Big Dog"}),
            ),
        ] {
            assert_eq!(tool(u), ("input.erase", want), "{u}");
        }
        // Files, history and the like are not text.
        for u in [
            "delete the file report.txt",
            "delete my notes",
            "erase the folder",
            "clear my browsing history",
            "remove the reminder",
            "delete the photo",
        ] {
            assert!(
                !matches!(
                    parse(u),
                    Some(Intent::Tool {
                        name: "input.erase",
                        ..
                    })
                ),
                "{u}"
            );
        }
    }

    #[test]
    fn windows() {
        let c = |a: &str, t: Option<&str>| match t {
            Some(t) => ("window.control", json!({"action": a, "target": t})),
            None => ("window.control", json!({"action": a})),
        };
        assert_eq!(tool("maximise chrome"), c("maximize", Some("chrome")));
        assert_eq!(tool("Maximize the window."), c("maximize", None));
        assert_eq!(tool("minimise this"), c("minimize", None));
        assert_eq!(
            tool("minimize the notepad window"),
            c("minimize", Some("notepad"))
        );
        assert_eq!(tool("bring it back"), c("restore", None));
        assert_eq!(tool("restore chrome"), c("restore", Some("chrome")));
        assert_eq!(tool("switch window"), c("next", None));
        assert_eq!(
            tool("minimize everything except chrome"),
            c("minimize_others", Some("chrome"))
        );
        assert_eq!(tool("make it full screen"), c("maximize", None));
        assert_eq!(
            tool("put chrome on the left"),
            ("window.arrange", json!({"how": "left", "target": "chrome"}))
        );
        assert_eq!(
            tool("snap this window to the right half"),
            ("window.arrange", json!({"how": "right"}))
        );
        assert_eq!(seq("put chrome and notepad side by side").len(), 2);
        for u in [
            "minimize the risk of failure in production",
            "restore my backup",
            "switch to the other account",
            "put the kettle on the left",
        ] {
            assert_eq!(parse(u), None, "{u}");
        }
    }

    #[test]
    fn keys_opening_and_positions() {
        assert_eq!(
            tool("press tab three times"),
            ("input.keys", json!({"keys": "tab tab tab"}))
        );
        assert_eq!(
            tool("hit the escape key"),
            ("input.keys", json!({"keys": "esc"}))
        );
        assert_eq!(
            tool("select all"),
            ("input.keys", json!({"keys": "ctrl+a"}))
        );
        assert_eq!(tool("click delete").0, "ui.click", "a button, not the key");
        assert_eq!(
            tool("open youtube"),
            ("web.open", json!({"site": "youtube"}))
        );
        assert_eq!(
            tool("search for lofi music on youtube"),
            (
                "web.open",
                json!({"site": "youtube", "query": "lofi music"})
            )
        );
        assert_eq!(
            tool("click the second video"),
            ("ui.click", json!({"nth": 2, "kind": "video"}))
        );
        assert_eq!(
            tool("play the first video"),
            ("ui.click", json!({"nth": 1, "kind": "video"}))
        );
        assert_eq!(tool("click 12"), ("ui.click", json!({"number": 12})));
        assert_eq!(
            tool("click number twenty three"),
            ("ui.click", json!({"number": 23}))
        );
        assert_eq!(tool("show numbers").0, "ui.numbers");
    }

    #[test]
    fn steps_need_every_part_understood() {
        assert_eq!(
            tool("open calculator and add 5 and 6"),
            tool("open calculator and type 5 plus 6")
        );
        assert_eq!(
            tool("open notepad and type hello and goodbye").1["text"],
            "hello and goodbye"
        );
        let s = seq("maximize chrome and scroll down");
        assert_eq!((s[0].0, s[1].0), ("window.control", "input.scroll"));
        let s = seq("erase that and type Hello World and press enter");
        assert_eq!(
            s[1],
            ("input.type", json!({"text": "Hello World", "submit": true}))
        );
        // One part only the model can do: it gets the whole sentence.
        assert_eq!(
            parse("open chrome and write an email to Priya about the trip"),
            None
        );
        assert_eq!(parse("click apps and go to the thing from before"), None);
    }
}
