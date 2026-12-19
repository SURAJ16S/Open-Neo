//! T0 fast path (master plan §6.1): common commands resolved by rules in well under 20 ms,
//! with no model involved. Anything ambiguous returns `None` and goes to the LLM.

use serde_json::{Value, json};

#[derive(Debug, Clone, PartialEq)]
pub enum Intent {
    /// "stop", "cancel", "never mind": the T0 interrupt detector (§24).
    Cancel,
    Undo,
    Tool {
        name: &'static str,
        args: Value,
    },
    /// Several tools in order, stopping at the first that fails.
    Steps(Vec<(&'static str, Value)>),
}

/// Strip politeness and the wake word so "Hey Neo, could you please open Chrome?" → "open chrome".
pub(crate) fn clean(u: &str) -> String {
    let mut s = u.trim().to_lowercase();
    s = s.trim_end_matches(['.', '!', '?']).to_string();
    for prefix in ["hey neo", "ok neo", "okay neo", "neo"] {
        if let Some(rest) = s.strip_prefix(prefix) {
            s = rest.trim_start_matches([',', ' ']).to_string();
        }
    }
    for prefix in [
        "please ",
        "can you ",
        "could you ",
        "would you ",
        "will you ",
        "please ",
    ] {
        if let Some(rest) = s.strip_prefix(prefix) {
            s = rest.to_string();
        }
    }
    for tail in [" please", " for me", " right now", " please", " for now"] {
        s = s.trim_end_matches(tail).trim_end_matches(',').to_string();
    }
    s.trim().to_string()
}

/// Words the recognizer commonly gets wrong for things Neo is asked to do, fixed before anything
/// reads the sentence. Whole words only, so "scrolling" is untouched.
const MISHEARD: &[(&str, &str)] = &[
    ("scrawl", "scroll"),
    ("scrawled", "scroll"),
    ("scrolls", "scroll"),
    ("skroll", "scroll"),
    ("note pad", "notepad"),
    ("note-pad", "notepad"),
    ("blue tooth", "bluetooth"),
    ("blue-tooth", "bluetooth"),
    ("wi fi", "wifi"),
    ("wi-fi", "wifi"),
    ("why fi", "wifi"),
    ("wife i", "wifi"),
    ("calc later", "calculator"),
    ("calculater", "calculator"),
    ("power shell", "powershell"),
    ("command prompt", "cmd"),
    ("magnify glass", "magnifying glass"),
    ("magnifier glass", "magnifying glass"),
    ("magnifying class", "magnifying glass"),
    ("hamburger man", "hamburger menu"),
    ("clique", "click"),
    ("klick", "click"),
    ("clic", "click"),
    ("go black", "go back"),
    ("go bag", "go back"),
    ("goback", "go back"),
    ("volume app", "volume up"),
    ("volume down", "volume down"),
    ("chrome", "chrome"),
    ("crome", "chrome"),
    ("krome", "chrome"),
    ("spot a fie", "spotify"),
    ("spotty fy", "spotify"),
    ("spot if i", "spotify"),
];

/// Fix known mishearings (whole words, case-insensitive). Text with nothing to fix comes back
/// exactly as heard.
pub fn fix_heard(text: &str) -> String {
    let lower = format!(" {} ", text.to_lowercase());
    if !MISHEARD
        .iter()
        .any(|(b, g)| b != g && lower.contains(&format!(" {b} ")))
    {
        return text.to_string();
    }
    let mut t = lower;
    for (bad, good) in MISHEARD {
        if bad != good {
            t = t.replace(&format!(" {bad} "), &format!(" {good} "));
        }
    }
    t.trim().to_string()
}

pub fn parse(utterance: &str) -> Option<Intent> {
    understand(utterance).or_else(|| {
        // Not in these words: try the other ways people say it ("fire up chrome").
        other_ways(&fix_heard(utterance), understand)
    })
}

fn other_ways(said: &str, rules: fn(&str) -> Option<Intent>) -> Option<Intent> {
    crate::ways::ways(said).into_iter().find_map(|w| match w {
        crate::ways::Way::Do(i) => Some(i),
        crate::ways::Way::Say(s) => rules(&s),
    })
}

fn understand(utterance: &str) -> Option<Intent> {
    let fixed = fix_heard(utterance);
    // "add milk, eggs and bread to my shopping list" is one request.
    if let Some(i) = crate::daily::lists(&unaddressed(&fixed)) {
        return Some(i);
    }
    if let Some(i) = crate::commands::steps(&unaddressed(&fixed)) {
        return Some(i);
    }
    one_command(utterance)
}

/// Without "Hey Neo, could you please", but with the user's capitals kept.
pub(crate) fn unaddressed(text: &str) -> String {
    let t = text.trim();
    let keep = clean(t);
    // `clean` lowercases and cuts at the ends only, so its result is a piece of the original.
    t.to_ascii_lowercase()
        .find(&keep)
        .and_then(|i| t.get(i..i + keep.len()))
        .unwrap_or(t)
        .to_string()
}

/// One command (no "and then").
pub(crate) fn parse_one(utterance: &str) -> Option<Intent> {
    one_command(utterance).or_else(|| other_ways(&fix_heard(utterance), one_command))
}

fn one_command(utterance: &str) -> Option<Intent> {
    let fixed = fix_heard(utterance);
    let u = clean(&fixed);
    if let Some(meant) = crate::ways::first(&u).filter(|m| *m != u) {
        return one_command(meant);
    }
    if u.is_empty() {
        return None;
    }
    if matches!(
        u.as_str(),
        "stop"
            | "cancel"
            | "never mind"
            | "nevermind"
            | "shut up"
            | "quiet"
            | "be quiet"
            | "stop talking"
            | "abort"
    ) {
        return Some(Intent::Cancel);
    }
    if matches!(
        u.as_str(),
        "undo" | "undo that" | "undo the last thing" | "revert that"
    ) {
        return Some(Intent::Undo);
    }
    if let Some(i) = crate::daily::parse(&unaddressed(&fixed)) {
        return Some(i);
    }
    // "open notepad and type hello", "type 7 plus 8 in calculator": known apps are handled here,
    // in code, so they never depend on the model chaining open, focus and type correctly.
    if let Some(i) = crate::files::parse(&unaddressed(&fixed)) {
        return Some(i);
    }
    let swapped = crate::commands::app_first(utterance);
    if let Some(i) = typing(swapped.as_deref().unwrap_or(utterance)) {
        return Some(i);
    }
    if let Some(i) = crate::editing::parse(&unaddressed(&fixed)) {
        return Some(i);
    }
    if let Some(i) = crate::commands::window(&u)
        && (matches!(i, Intent::Steps(_)) || !u.contains(" and "))
    {
        return Some(i);
    }
    // A fact may hold an "and" ("I like tea and coffee") unless a second request follows it.
    if ![
        "and open ",
        "and set ",
        "and remind ",
        "and then ",
        "and play ",
        "and close ",
    ]
    .iter()
    .any(|w| u.contains(w))
        && let Some(i) = remember(utterance)
    {
        return Some(i);
    }
    // Compound requests ("open X, set a timer and mute Y") need the planner: taking just one
    // part here would silently drop the rest. Windows' own page names don't count.
    let mut parts = u.clone();
    for page in [
        "bluetooth and devices",
        "network and internet",
        "time and language",
        "privacy and security",
        "date and time",
        "language and region",
        "power and battery",
    ] {
        parts = parts.replace(page, "page");
    }
    if [", ", " and ", " then ", " also "]
        .iter()
        .any(|w| parts.contains(w))
    {
        return None;
    }
    if matches!(
        u.as_str(),
        "what time is it"
            | "what's the time"
            | "whats the time"
            | "time"
            | "what is the time"
            | "what's the date"
            | "what day is it"
    ) {
        return Some(Intent::Tool {
            name: "time.now",
            args: json!({}),
        });
    }
    let early = [
        crate::commands::click_nth(&u),
        crate::commands::keys(&u),
        crate::commands::erase(&u, &unaddressed(&fixed)),
        crate::commands::open(&u),
        crate::commands::look(&u),
        click_or_nav(&u),
    ];
    if let Some(i) = early.into_iter().flatten().next() {
        return Some(i);
    }
    if let Some(i) = pc(&u) {
        return Some(i);
    }
    if let Some(i) = radio(&u) {
        return Some(i);
    }
    if let Some(i) = web(&u) {
        return Some(i);
    }
    for verb in ["open ", "launch ", "start "] {
        if let Some(app) = u.strip_prefix(verb) {
            let app = app.trim_start_matches("up ").trim();
            if neo_skills::builtin::system::resolve_app(app).is_some() {
                return Some(Intent::Tool {
                    name: "apps.open",
                    args: json!({ "name": app }),
                });
            }
        }
    }
    if let Some(name) = u.strip_prefix("call me ") {
        // Preserve the user's capitalisation of the name.
        let original = utterance.trim().trim_end_matches(['.', '!']);
        let idx = original
            .to_lowercase()
            .rfind("call me ")
            .map(|i| i + 8)
            .unwrap_or(0);
        let name = original.get(idx..).unwrap_or(name).trim();
        if !name.is_empty() && name.split_whitespace().count() <= 3 {
            return Some(Intent::Tool {
                name: "memory.remember",
                args: json!({ "key": "preferred_name", "value": name }),
            });
        }
    }
    if let Some(i) = timer(&u) {
        return Some(i);
    }
    reminder(&u, utterance)
}

/// "Remember that my locker code is on the blue note": always saved, never just agreed to.
fn remember(utterance: &str) -> Option<Intent> {
    let said = utterance.trim().trim_end_matches(['.', '!']);
    let lower = said.to_ascii_lowercase(); // same byte positions as `said`
    let at = ["remember that ", "remember my "].iter().find_map(|p| {
        let i = lower.find(p)?;
        let lead = lower[..i].trim().trim_end_matches(',');
        matches!(lead, "" | "please" | "neo" | "neo, please" | "hey neo")
            .then(|| i + "remember ".len())
    })?;
    let fact = said[at..].trim();
    let fact = fact.strip_prefix("that ").unwrap_or(fact).trim();
    let low = fact.to_ascii_lowercase();
    // "my locker code is X" -> locker_code: X; anything else is kept whole.
    let split = [" is ", " are "]
        .iter()
        .filter_map(|v| Some((low.find(v)?, v.len())))
        .min();
    let (about, value) = match split {
        Some((i, n)) => (&low[..i], fact[i + n..].trim()),
        None => (low.as_str(), fact),
    };
    let key: Vec<&str> = about
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty() && !matches!(*w, "my" | "the" | "a" | "i" | "s"))
        .take(5)
        .collect();
    let key = match key.join("_").as_str() {
        "" => return None,
        "name" => "preferred_name".to_string(),
        k => k.to_string(),
    };
    // Whose fact it is must survive: "Priya is my manager" needs both halves.
    let value = if about.starts_with("my ") {
        value
    } else {
        fact
    };
    (!value.is_empty() && value.split_whitespace().count() >= 1).then(|| Intent::Tool {
        name: "memory.remember",
        args: json!({ "key": key, "value": value }),
    })
}

/// Apps Neo can type into on its own, by the names people use.
const TYPE_APPS: &[(&str, &str)] = &[
    ("notepad", "notepad"),
    ("calculator", "calculator"),
    ("calc", "calculator"),
    ("paint", "paint"),
    ("wordpad", "wordpad"),
    ("command prompt", "cmd"),
    ("cmd", "cmd"),
    ("powershell", "powershell"),
    ("power shell", "powershell"),
    ("terminal", "terminal"),
    ("windows terminal", "terminal"),
];

const SHELLS: &[&str] = &["cmd", "powershell", "terminal"];

/// The app typing goes to, by any of its names.
pub(crate) fn type_app(name: &str) -> Option<&'static str> {
    let s = name
        .trim()
        .trim_start_matches("the ")
        .trim_end_matches(" app");
    TYPE_APPS.iter().find(|(k, _)| *k == s).map(|(_, v)| *v)
}

fn app_type(app: &'static str, text: &str) -> Option<Intent> {
    app_type_submit(app, text, false)
}

fn app_type_submit(app: &'static str, text: &str, submit: bool) -> Option<Intent> {
    let text = match app {
        "cmd" | "powershell" | "terminal" | "calculator" => crate::commands::shell_text(app, text),
        _ => crate::editing::to_write(text, chrono::Local::now()),
    };
    (!text.is_empty()).then(|| Intent::Tool {
        name: "app.type",
        args: if submit {
            json!({ "app": app, "text": text, "submit": true })
        } else {
            json!({ "app": app, "text": text })
        },
    })
}

/// Typing requests, with the user's own capitalisation kept: "open notepad and type Hello",
/// "type Hello in notepad", "calculate 7 plus 8 in the calculator", "type Hello" (front window).
fn typing(original: &str) -> Option<Intent> {
    let mut orig = original
        .trim()
        .trim_end_matches(['.', '!', '?'])
        .trim()
        .to_string();
    let mut low = orig.to_lowercase();
    if low.len() != orig.len() {
        return None; // unusual characters: leave it to the model
    }
    for p in [
        "hey neo ",
        "neo ",
        "please ",
        "can you ",
        "could you ",
        "would you ",
        "will you ",
    ] {
        while low.starts_with(p) {
            orig = orig[p.len()..].to_string();
            low = low[p.len()..].to_string();
        }
    }
    let now = chrono::Local::now();
    if let Some(i) = crate::editing::named_box(&orig, now) {
        return Some(i);
    }
    let find_app = |s: &str| -> Option<&'static str> {
        let s = s
            .trim()
            .trim_start_matches("the ")
            .trim_end_matches(" app")
            .trim_end_matches(" window")
            .trim();
        TYPE_APPS.iter().find(|(k, _)| *k == s).map(|(_, v)| *v)
    };
    // "open notepad and type hello"
    for open in ["open ", "launch ", "start "] {
        if let Some(rest) = low.strip_prefix(open) {
            for join in [
                " and type ",
                " then type ",
                " and enter ",
                " and calculate ",
                " and compute ",
                " and then type ",
            ] {
                if let Some(i) = rest.find(join)
                    && let Some(app) = find_app(&rest[..i])
                {
                    return app_type(app, &orig[open.len() + i + join.len()..]);
                }
            }
        }
    }
    // "type dir in powershell and press enter"
    for tail in [
        " and press enter",
        " and hit enter",
        " and run it",
        " then press enter",
    ] {
        if let Some(head) = low.strip_suffix(tail)
            && let Some(rest) = head.strip_prefix("type ")
        {
            for prep in [" in the ", " into the ", " in ", " into "] {
                if let Some(i) = rest.rfind(prep)
                    && let Some(app) = find_app(&rest[i + prep.len()..])
                    && SHELLS.contains(&app)
                {
                    return app_type_submit(app, &orig["type ".len().."type ".len() + i], true);
                }
            }
        }
    }
    // "type hello in notepad"
    if let Some(rest) = low.strip_prefix("type ") {
        for prep in [
            " in the ",
            " into the ",
            " on the ",
            " in ",
            " into ",
            " on ",
            " using the ",
            " using ",
        ] {
            if let Some(i) = rest.rfind(prep)
                && let Some(app) = find_app(&rest[i + prep.len()..])
            {
                return app_type(app, &orig["type ".len().."type ".len() + i]);
            }
        }
    }
    // "run ipconfig in command prompt", "execute dir in powershell"
    for verb in ["run ", "execute "] {
        if let Some(rest) = low.strip_prefix(verb) {
            for prep in [
                " in the ",
                " in ",
                " on the ",
                " on ",
                " into the ",
                " into ",
            ] {
                if let Some(i) = rest.rfind(prep)
                    && let Some(app) = find_app(&rest[i + prep.len()..])
                    && SHELLS.contains(&app)
                {
                    return app_type_submit(app, &orig[verb.len()..verb.len() + i], true);
                }
            }
        }
    }
    // "calculate 7 plus 8 in the calculator"
    for verb in [
        "calculate ",
        "compute ",
        "what is ",
        "what's ",
        "whats ",
        "work out ",
        "do ",
    ] {
        if let Some(rest) = low.strip_prefix(verb) {
            for suffix in [
                " in the calculator",
                " on the calculator",
                " using the calculator",
                " with the calculator",
                " in calculator",
                " on calculator",
                " using calculator",
                " with calculator",
                " in calc",
            ] {
                if let Some(expr) = rest.strip_suffix(suffix) {
                    return app_type("calculator", expr);
                }
            }
        }
    }
    // "type hello": into whatever is in front. Not "type of music", "type is a keyword".
    if let Some(rest) = low.strip_prefix("type ")
        && !rest.trim().is_empty()
        && (crate::editing::asks_capitals(rest)
            || ![
                "of ",
                "is ",
                "in ",
                "on ",
                "to ",
                "for ",
                "it ",
                "that ",
                "the difference",
            ]
            .iter()
            .any(|w| rest.starts_with(w)))
    {
        let said = &orig["type ".len()..];
        // A command for a terminal is typed as it is; anything else may name its punctuation.
        let shell = crate::commands::is_shell_command(said);
        let text = match shell {
            true => crate::commands::maybe_shell_text(said),
            false => crate::editing::to_write(said, now),
        };
        return tool("input.type", json!({ "text": text }));
    }
    None
}

fn title_case(s: &str) -> String {
    s.split_whitespace()
        .map(|w| {
            let mut c = w.chars();
            c.next()
                .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Weather and web search: "weather in London tomorrow", "search the web for rust async".
/// "turn off wifi", "bluetooth on", "is bluetooth on", "wifi status".
fn radio(u: &str) -> Option<Intent> {
    let n = u.replace("wi-fi", "wifi").replace("wi fi", "wifi");
    let device = if n.contains("bluetooth") {
        "bluetooth"
    } else if n.contains("wifi") {
        "wifi"
    } else {
        return None;
    };
    // Only short, plain commands: longer sentences ("my wifi is slow, fix it") go to the model.
    let words: Vec<&str> = n.split_whitespace().collect();
    if words.len() > 6 || n.contains('?') && !n.starts_with("is ") {
        return None;
    }
    let rest = n
        .replace(device, " ")
        .replace(" the ", " ")
        .replace(" my ", " ");
    let rest = rest.split_whitespace().collect::<Vec<_>>().join(" ");
    let on = ["turn on", "switch on", "enable", "on", "start"];
    let off = ["turn off", "switch off", "disable", "off", "stop"];
    let state = if on.contains(&rest.as_str()) || on.iter().any(|p| rest == format!("{p} the")) {
        "on"
    } else if off.contains(&rest.as_str()) {
        "off"
    } else if matches!(
        rest.as_str(),
        "status" | "is on" | "is it on" | "is turned on" | "is enabled" | "is off"
    ) {
        return tool("radio.get", json!({ "device": device }));
    } else {
        return None;
    };
    tool("radio.set", json!({ "device": device, "state": state }))
}

/// Apps a click can be aimed at by name: "click apps in settings".
const CLICK_APPS: &[&str] = &[
    "settings",
    "chrome",
    "google chrome",
    "edge",
    "firefox",
    "explorer",
    "file explorer",
    "notepad",
    "calculator",
    "spotify",
    "vs code",
    "visual studio code",
    "terminal",
    "camera",
    "paint",
    "word",
    "excel",
    "outlook",
    "teams",
    "whatsapp",
    "discord",
    "slack",
    "photos",
    "store",
    "microsoft store",
    "task manager",
    "browser",
];

/// "go back", "go forward", "click apps in settings", "click the magnifying glass", "right click X".
/// "the bluetooth and devices option" -> "bluetooth and devices".
fn click_name(s: &str) -> String {
    let mut n = s
        .trim()
        .trim_start_matches("on ")
        .trim_start_matches("the ")
        .trim();
    for tail in [" option", " button", " icon", " tab", " item", " link"] {
        n = n.strip_suffix(tail).unwrap_or(n);
    }
    n.trim().to_string()
}

fn click_or_nav(u: &str) -> Option<Intent> {
    // "tap on those three dots at the top right to see more": the thing is "three dots".
    let mut short = u.replace(" on those ", " on ").replace(" on that ", " on ");
    for extra in [
        " at the top",
        " at the bottom",
        " in the corner",
        " in the top",
        " to see ",
        " so that ",
        " on this page",
        " on the page",
        " on the screen",
        " on my screen",
    ] {
        if let Some(i) = short.find(extra)
            && i > 8
            && ["click ", "tap ", "right click ", "double click "]
                .iter()
                .any(|v| short.starts_with(v))
        {
            short.truncate(i);
        }
    }
    let u = short.as_str();
    let dir = match u {
        "go back"
        | "back"
        | "navigate back"
        | "previous page"
        | "go to the previous page"
        | "go back a page"
        | "go back one page"
        | "go to previous page" => Some("back"),
        "go forward"
        | "forward"
        | "navigate forward"
        | "next page"
        | "go forward a page"
        | "go to the next page" => Some("forward"),
        "go up" | "go up a level" | "go up one level" | "go up a folder" | "go up one folder"
        | "parent folder" => Some("up"),
        _ => None,
    };
    if let Some(d) = dir {
        return tool("nav.go", json!({ "direction": d }));
    }
    // "in settings choose bluetooth and devices": the app first, then the verb.
    let lead = CLICK_APPS.iter().find_map(|a| {
        let rest = u.strip_prefix("in ")?.strip_prefix(a)?.trim_start();
        let rest = [
            "click on ",
            "click ",
            "choose ",
            "select ",
            "pick ",
            "press ",
            "tap ",
            "hit ",
        ]
        .iter()
        .find_map(|v| rest.strip_prefix(v))?;
        Some((*a, rest))
    });
    if let Some((app, rest)) = lead {
        let name = click_name(rest);
        if !name.is_empty() {
            return tool("ui.click", json!({ "name": name, "target": app }));
        }
    }
    let (button, rest) = if let Some(r) = u.strip_prefix("right click ") {
        ("right", r)
    } else if let Some(r) = u.strip_prefix("double click ") {
        ("double", r)
    } else {
        let r = u
            .strip_prefix("click on ")
            .or_else(|| u.strip_prefix("click "))
            .or_else(|| u.strip_prefix("tap on "))
            .or_else(|| u.strip_prefix("tap "))
            .or_else(|| u.strip_prefix("press the "))
            .or_else(|| u.strip_prefix("hit the "))?;
        ("left", r)
    };
    let rest = rest
        .trim_start_matches("on ")
        .trim_start_matches("the ")
        .trim();
    let mut name = rest.to_string();
    let mut target = None;
    if let Some(i) = rest.rfind(" in ") {
        let app = rest[i + 4..].trim().trim_start_matches("the ");
        if CLICK_APPS.contains(&app) {
            name = rest[..i].trim().to_string();
            target = Some(app.to_string());
        }
    }
    let name = name
        .trim_start_matches("on ")
        .trim_start_matches("the ")
        .trim()
        .to_string();
    if name.is_empty()
        || name.split_whitespace().count() > 5
        || matches!(
            name.as_str(),
            "here" | "it" | "that" | "this" | "there" | "something" | "anything"
        )
    {
        return None;
    }
    let mut args = if button == "left" {
        json!({ "name": name })
    } else {
        json!({ "text": name, "button": button })
    };
    if let Some(t) = target {
        args["target"] = t.into();
    }
    tool(
        if button == "left" {
            "ui.click"
        } else {
            "screen.click"
        },
        args,
    )
}

fn web(u: &str) -> Option<Intent> {
    for p in [
        "my city is ",
        "i live in ",
        "set my city to ",
        "my home city is ",
        "i am in ",
        "i'm in ",
    ] {
        if let Some(city) = u.strip_prefix(p)
            && (1..=3).contains(&city.split_whitespace().count())
        {
            return tool(
                "memory.remember",
                json!({ "key": "city", "value": title_case(city.trim()) }),
            );
        }
    }
    for p in [
        "search the web for ",
        "search the internet for ",
        "search online for ",
        "search google for ",
        "web search for ",
        "web search ",
        "google ",
    ] {
        if let Some(q) = u.strip_prefix(p)
            && q.split_whitespace().count() >= 1
            && q.len() >= 2
        {
            return tool("web.search", json!({ "query": q.trim() }));
        }
    }
    let starts = [
        "what's the weather",
        "what is the weather",
        "whats the weather",
        "how's the weather",
        "hows the weather",
        "how is the weather",
        "check the weather",
        "tell me the weather",
        "get the weather",
        "weather forecast",
        "the weather",
        "weather",
        "forecast",
    ]
    .iter()
    .find(|p| u.starts_with(**p))?;
    let mut rest = u[starts.len()..].trim().to_string();
    let mut when = "now";
    for (k, v) in [
        (" for this week", "week"),
        (" this week", "week"),
        (" for the week", "week"),
        (" for the next few days", "week"),
        (" for tomorrow", "tomorrow"),
        (" tomorrow", "tomorrow"),
        (" for today", "today"),
        (" today", "today"),
        (" right now", "now"),
        (" now", "now"),
    ] {
        let spaced = format!(" {rest}");
        if let Some(r) = spaced.strip_suffix(k) {
            when = v;
            rest = r.trim().to_string();
            break;
        }
    }
    // Optional filler, then a place only when introduced by in / for / at ("weather in Pune").
    for filler in ["like ", "forecast "] {
        if let Some(r) = rest.strip_prefix(filler) {
            rest = r.trim().to_string();
        }
    }
    if matches!(
        rest.as_str(),
        "like" | "outside" | "here" | "out there" | "outside right now"
    ) {
        rest.clear();
    }
    let mut args = json!({ "when": when });
    if !rest.is_empty() {
        let place = ["in ", "for ", "at "]
            .iter()
            .find_map(|l| rest.strip_prefix(l))
            .map(str::trim)?; // anything else ("app called", "like in the movie") goes to the model
        if place.is_empty()
            || place.split_whitespace().count() > 4
            || place
                .split_whitespace()
                .any(|w| matches!(w, "the" | "a" | "my" | "movie" | "app"))
        {
            return None;
        }
        args["location"] = title_case(place).into();
    }
    tool("weather.get", args)
}

fn tool(name: &'static str, args: Value) -> Option<Intent> {
    Some(Intent::Tool { name, args })
}

/// Media, volume, windows, lock and status: one-breath commands that need no model.
fn pc(u: &str) -> Option<Intent> {
    if matches!(
        u,
        "what did i copy"
            | "what did i copy to the clipboard"
            | "what is on my clipboard"
            | "what's on my clipboard"
            | "whats on my clipboard"
            | "what's in my clipboard"
            | "read my clipboard"
            | "read the clipboard"
            | "what is in my clipboard"
    ) {
        return tool("clipboard.read", json!({}));
    }
    let media = |a: &str| tool("media.control", json!({ "action": a }));
    let vol = |a: &str| tool("volume.set", json!({ "action": a }));
    let bright = |a: &str| tool("brightness.set", json!({ "action": a }));
    let u = u.trim_start_matches("neo ");
    match u {
        "pause" | "pause it" | "pause the music" | "pause music" | "pause the song"
        | "pause the video" | "stop the music" | "stop the song" | "stop music" => {
            return media("pause");
        }
        "play" | "resume" | "play music" | "play the music" | "resume the music"
        | "resume music" | "unpause" | "continue playing" | "play it" => return media("play"),
        "next" | "next song" | "next track" | "skip" | "skip it" | "skip this"
        | "skip this song" | "skip the song" | "skip song" | "play the next song" => {
            return media("next");
        }
        "previous"
        | "previous song"
        | "previous track"
        | "last song"
        | "go back a song"
        | "play the previous song"
        | "play the last song" => return media("previous"),
        "what's playing"
        | "whats playing"
        | "what is playing"
        | "what song is this"
        | "what's this song"
        | "which song is this"
        | "what song is playing" => {
            return tool("media.now", json!({}));
        }
        "what's the volume"
        | "whats the volume"
        | "what is the volume"
        | "volume"
        | "volume level"
        | "what's the volume level"
        | "what's the sound level"
        | "what is the sound level"
        | "sound level"
        | "how loud is it"
        | "how loud is it right now"
        | "what's the volume right now"
        | "what volume is it at"
        | "what's the volume at"
        | "check the volume"
        | "check volume"
        | "is it muted" => {
            return tool("volume.get", json!({}));
        }
        "take a screenshot"
        | "screenshot"
        | "take screenshot"
        | "capture the screen"
        | "capture my screen"
        | "capture screen"
        | "take a screenshot of my screen"
        | "take a screenshot of the screen"
        | "screenshot my screen"
        | "screenshot the screen"
        | "save a screenshot"
        | "grab a screenshot" => {
            return tool("screen.capture", json!({}));
        }
        "screenshot this window"
        | "take a screenshot of this window"
        | "take a screenshot of this"
        | "screenshot the window"
        | "capture this window" => {
            return tool("screen.capture", json!({ "window_only": true }));
        }
        "take a photo"
        | "take a picture"
        | "take a selfie"
        | "take a photo of me"
        | "take a picture of me"
        | "capture a photo"
        | "capture an image"
        | "click a photo"
        | "click a picture"
        | "take photo"
        | "take picture"
        | "capture image"
        | "capture the image"
        | "take a photo with the camera"
        | "capture a photo with the camera" => {
            return tool("camera.capture", json!({}));
        }
        "what do you see"
        | "what can you see"
        | "what do you see now"
        | "look at me"
        | "what am i holding"
        | "what is in front of you"
        | "what's in front of you"
        | "what is in front of the camera"
        | "what do you see through the camera"
        | "what can you see through the camera"
        | "look through the camera"
        | "see through the camera"
        | "describe what you see"
        | "what's in front of the camera"
        | "what's visible on the camera"
        | "what is visible on the camera"
        | "what is on the camera"
        | "what's on the camera" => {
            return tool("vision.look", json!({ "source": "camera" }));
        }
        "close the camera"
        | "close camera"
        | "close the camera app"
        | "close camera app"
        | "turn off the camera"
        | "stop the camera"
        | "shut the camera" => {
            return tool("window.close", json!({ "target": "camera" }));
        }
        "close this window"
        | "close this"
        | "close the window"
        | "close the current window"
        | "close the active window" => {
            return tool("window.close", json!({}));
        }
        "mute" | "mute it" | "mute the sound" | "mute the volume" | "mute sound" => {
            return vol("mute");
        }
        "unmute" | "unmute it" | "unmute the sound" | "sound on" => return vol("unmute"),
        "volume up"
        | "turn it up"
        | "turn the volume up"
        | "turn up the volume"
        | "louder"
        | "increase the volume"
        | "raise the volume" => return vol("up"),
        "volume down"
        | "turn it down"
        | "turn the volume down"
        | "turn down the volume"
        | "quieter"
        | "lower the volume"
        | "decrease the volume"
        | "reduce the volume" => {
            return vol("down");
        }
        "brightness"
        | "brightness level"
        | "what's the brightness"
        | "whats the brightness"
        | "what is the brightness"
        | "check the brightness"
        | "what's the screen brightness" => {
            return tool("brightness.get", json!({}));
        }
        "brightness up"
        | "brighter"
        | "increase the brightness"
        | "increase brightness"
        | "turn the brightness up"
        | "turn up the brightness"
        | "raise the brightness"
        | "make the screen brighter"
        | "make it brighter"
        | "brighten the screen" => {
            return bright("up");
        }
        "brightness down"
        | "dimmer"
        | "dim the screen"
        | "dim it"
        | "dim the display"
        | "reduce the brightness"
        | "reduce brightness"
        | "decrease the brightness"
        | "decrease brightness"
        | "lower the brightness"
        | "turn the brightness down"
        | "turn down the brightness"
        | "make the screen dimmer"
        | "make it dimmer"
        | "lower brightness"
        | "less brightness" => {
            return bright("down");
        }
        "lock the pc" | "lock the computer" | "lock my pc" | "lock my computer"
        | "lock the screen" | "lock my screen" | "lock" | "lock pc" | "lock computer" => {
            return tool("system.lock", json!({}));
        }
        "minimize everything"
        | "minimize all"
        | "minimise everything"
        | "minimise all"
        | "minimize all windows"
        | "minimise all windows" => {
            return tool("window.control", json!({ "action": "minimize_all" }));
        }
        "show desktop" | "show the desktop" | "show me the desktop" => {
            return tool("window.control", json!({ "action": "show_desktop" }));
        }
        "battery"
        | "battery level"
        | "how much battery"
        | "how much battery is left"
        | "how much battery do i have"
        | "what's my battery"
        | "what's the battery level" => {
            return tool("system.status", json!({}));
        }
        _ => {}
    }
    // Typing and keys: "press enter", "press control s", "scroll down".
    if let Some(rest) = u.strip_prefix("press ") {
        let keys = rest
            .trim()
            .replace(" plus ", "+")
            .replace("control", "ctrl")
            .replace("escape", "esc");
        let known = [
            "enter",
            "tab",
            "esc",
            "space",
            "backspace",
            "delete",
            "up",
            "down",
            "left",
            "right",
            "home",
            "end",
            "page up",
            "page down",
        ];
        let is_chord =
            keys.starts_with("ctrl ") || keys.starts_with("alt ") || keys.starts_with("shift ");
        if known.contains(&keys.as_str()) || is_chord {
            let keys = if is_chord {
                keys.replacen(' ', "+", 1).replace(' ', "")
            } else {
                keys.replace("page up", "pageup")
                    .replace("page down", "pagedown")
            };
            return tool("input.keys", json!({ "keys": keys }));
        }
    }
    for (phrase, dir) in [
        ("scroll down", "down"),
        ("scroll up", "up"),
        ("scroll left", "left"),
        ("scroll right", "right"),
    ] {
        if u == phrase {
            return tool("input.scroll", json!({ "direction": dir }));
        }
    }
    for (phrase, how) in [
        ("snap this window left", "left"),
        ("snap this window right", "right"),
        ("snap left", "left"),
        ("snap right", "right"),
        ("put this window on the left", "left"),
        ("put this window on the right", "right"),
        ("center this window", "center"),
        ("maximize this window", "maximize"),
    ] {
        if u == phrase {
            return tool("window.arrange", json!({ "how": how }));
        }
    }
    // Any phrasing about the brightness: "reduce the screen brightness a bit", "make brightness lower".
    // Not a question about it: "how do I increase brightness in Windows".
    let asks = [
        "how ", "why ", "what ", "when ", "where ", "who ", "is ", "does ", "should ", "did ",
    ]
    .iter()
    .any(|w| u.starts_with(w));
    if !asks && (u.contains("brightness") || u.contains("dim the") || u.contains("dim my")) {
        let has = |ws: &[&str]| ws.iter().any(|w| u.split_whitespace().any(|x| x == *w));
        let n = u.split_whitespace().rev().find_map(|w| {
            w.trim_end_matches('%')
                .parse::<u32>()
                .ok()
                .filter(|n| *n <= 100)
        });
        if has(&["to", "at"])
            && let Some(n) = n
        {
            return tool("brightness.set", json!({ "action": "set", "value": n }));
        }
        if has(&[
            "reduce", "lower", "decrease", "down", "dim", "less", "darker", "dimmer",
        ]) {
            return bright("down");
        }
        if has(&[
            "increase", "raise", "up", "more", "brighter", "brighten", "higher", "boost",
        ]) {
            return bright("up");
        }
    }
    // "brightness 30", "set the brightness to 30 percent", "brightness to fifty"
    for prefix in [
        "set the brightness to ",
        "set brightness to ",
        "set the screen brightness to ",
        "brightness to ",
        "brightness ",
    ] {
        if let Some(rest) = u.strip_prefix(prefix) {
            let rest = rest
                .trim()
                .trim_end_matches(" percent")
                .trim_end_matches('%')
                .trim();
            if let Some(n) = percent(rest) {
                return tool("brightness.set", json!({ "action": "set", "value": n }));
            }
        }
    }
    // "volume 30", "set the volume to 30 percent", "volume to fifty"
    for prefix in [
        "set the volume to ",
        "set volume to ",
        "volume to ",
        "volume at ",
        "volume ",
        "change the volume to ",
        "turn the volume to ",
    ] {
        if let Some(rest) = u.strip_prefix(prefix) {
            let n = rest
                .trim_end_matches(" percent")
                .trim_end_matches('%')
                .trim();
            if let Some(n) = percent(n) {
                return tool("volume.set", json!({ "action": "set", "value": n }));
            }
        }
    }
    if let Some(app) = u.strip_prefix("close ") {
        let app = app.trim().trim_start_matches("the ");
        if neo_skills::builtin::system::resolve_app(app).is_some() {
            return tool("window.close", json!({ "target": app }));
        }
    }
    // "switch to chrome": only apps Neo knows, anything else goes to the model.
    for verb in ["switch to ", "go to "] {
        if let Some(app) = u.strip_prefix(verb) {
            let app = app.trim();
            if neo_skills::builtin::system::resolve_app(app).is_some() {
                return tool(
                    "window.control",
                    json!({ "action": "focus", "target": app }),
                );
            }
        }
    }
    None
}

/// "30", "thirty", "a hundred" → 0-100.
fn percent(s: &str) -> Option<u32> {
    if let Ok(n) = s.parse::<u32>() {
        return (n <= 100).then_some(n);
    }
    const TENS: &[(&str, u32)] = &[
        ("zero", 0),
        ("ten", 10),
        ("twenty", 20),
        ("thirty", 30),
        ("forty", 40),
        ("fifty", 50),
        ("sixty", 60),
        ("seventy", 70),
        ("eighty", 80),
        ("ninety", 90),
        ("hundred", 100),
        ("a hundred", 100),
        ("one hundred", 100),
        ("max", 100),
        ("full", 100),
        ("half", 50),
        ("five", 5),
        ("fifteen", 15),
        ("twenty five", 25),
        ("seventy five", 75),
    ];
    let s = s.replace('-', " ");
    TENS.iter().find(|(w, _)| *w == s).map(|(_, n)| *n)
}

fn timer(u: &str) -> Option<Intent> {
    if !u.contains("timer")
        || u.contains("cancel")
        || u.contains("stop")
        || u.contains("list")
        || u.contains("how")
    {
        return None;
    }
    let minutes = duration_minutes(u)?;
    let label = u
        .split(" for ")
        .nth(1)
        .filter(|rest| duration_minutes(rest).is_none())
        .map(|s| s.trim().to_string());
    let mut args = json!({ "minutes": minutes });
    if let Some(l) = label.filter(|l| !l.is_empty()) {
        args["label"] = json!(l);
    }
    Some(Intent::Tool {
        name: "timer.set",
        args,
    })
}

/// "every day at 9 am" at the start or end of a reminder → (repeat, clock, what is left).
fn repeating(rest: &str) -> Option<(String, String, String)> {
    let from = ["every ", "on "]
        .iter()
        .filter_map(|w| {
            if rest.starts_with(w) {
                Some(0)
            } else {
                rest.find(&format!(" {w}")).map(|i| i + 1)
            }
        })
        .min()?;
    let (before, tail) = rest.split_at(from);
    let (days, after) = tail.split_once(" at ")?;
    neo_skills::builtin::schedule::parse_days(days)?;
    let (clock, what) = match after.split_once(" to ") {
        Some((c, w)) if before.is_empty() => (c, w),
        None if before.starts_with("to ") => (after, before["to ".len()..].trim()),
        _ => return None,
    };
    let mut clock = clock.trim().to_string();
    if !looks_like_clock(&clock) {
        clock += match days {
            d if d.contains("morning") => " am",
            d if d.contains("evening") || d.contains("night") => " pm",
            _ => return None,
        };
    }
    Some((days.trim().to_string(), clock, what.trim().to_string()))
}

fn reminder(u: &str, original: &str) -> Option<Intent> {
    for p in [
        "stop reminding me to ",
        "stop reminding me about ",
        "cancel the reminder to ",
        "cancel my reminder to ",
        "cancel the reminder about ",
        "delete the reminder to ",
        "delete my reminder to ",
    ] {
        if let Some(what) = u.strip_prefix(p) {
            return Some(Intent::Tool {
                name: "reminder.cancel",
                args: json!({ "text": what }),
            });
        }
    }
    let rest = u.strip_prefix("remind me ")?;
    if let Some((repeat, at, what)) = repeating(rest) {
        return Some(Intent::Tool {
            name: "reminder.add",
            args: json!({ "text": tail_like(original, &what), "at": at, "repeat": repeat }),
        });
    }
    let orig_rest = &original.trim().trim_end_matches(['.', '!'])
        [original.to_lowercase().find("remind me ")? + 10..];
    // "in 10 minutes to stretch"
    if rest.starts_with("in ") {
        let (when, what) = rest.split_once(" to ")?;
        let minutes = duration_minutes(when)?;
        let text = tail_like(orig_rest, what);
        return Some(Intent::Tool {
            name: "reminder.add",
            args: json!({ "text": text, "in_minutes": minutes }),
        });
    }
    // "at 6 pm to call dad"
    if let Some(r) = rest.strip_prefix("at ") {
        let (when, what) = r.split_once(" to ")?;
        return Some(Intent::Tool {
            name: "reminder.add",
            args: json!({ "text": tail_like(orig_rest, what), "at": when.trim() }),
        });
    }
    // "to call mom in ten minutes"
    if let Some((what, when)) = rest.strip_prefix("to ").and_then(|r| r.rsplit_once(" in "))
        && when.split_whitespace().count() <= 4
        && ["minute", "min", "hour", "second"]
            .iter()
            .any(|t| when.contains(t))
        && let Some(minutes) = duration_minutes(when)
    {
        return Some(Intent::Tool {
            name: "reminder.add",
            args: json!({ "text": tail_like(orig_rest, what), "in_minutes": minutes }),
        });
    }
    // "to call dad at 6 pm"
    if let Some(r) = rest.strip_prefix("to ") {
        let (what, when) = r.rsplit_once(" at ")?;
        if !looks_like_clock(when) {
            return None;
        }
        let text = tail_like(orig_rest, what);
        let text = text
            .rsplit_once(" at ")
            .map(|(t, _)| t.to_string())
            .unwrap_or(text);
        return Some(Intent::Tool {
            name: "reminder.add",
            args: json!({ "text": text, "at": when.trim() }),
        });
    }
    None
}

/// Recover the original-case version of `lower_part` from `original`.
fn tail_like(original: &str, lower_part: &str) -> String {
    let lo = original.to_lowercase();
    match lo.find(lower_part) {
        Some(i) => original[i..i + lower_part.len()].trim().to_string(),
        None => lower_part.trim().to_string(),
    }
}

fn looks_like_clock(s: &str) -> bool {
    let s = s.trim();
    s == "noon" || s == "midnight" || s.ends_with("am") || s.ends_with("pm") || s.contains(':')
}

/// "20 minute", "twenty minutes", "1.5 hours", "half an hour", "90 seconds", "an hour" → minutes.
pub fn duration_minutes(s: &str) -> Option<f64> {
    if s.contains("half an hour") || s.contains("half hour") {
        return Some(30.0);
    }
    let words: Vec<&str> = s
        .split(|c: char| c.is_whitespace() || c == '-')
        .filter(|w| !w.is_empty())
        .collect();
    for (i, w) in words.iter().enumerate() {
        // Compact forms: "20min", "5mins", "5m".
        if let Some(n) = ["mins", "min", "m"]
            .iter()
            .find_map(|suf| w.strip_suffix(suf)?.parse::<f64>().ok())
        {
            return Some(n);
        }
        let factor = if w.starts_with("min") {
            1.0
        } else if w.starts_with("hour") || w.starts_with("hr") {
            60.0
        } else if w.starts_with("sec") {
            1.0 / 60.0
        } else {
            continue;
        };
        let Some(prev) = i.checked_sub(1).map(|j| words[j]) else {
            continue;
        };
        let n = match prev.parse::<f64>() {
            Ok(n) => n,
            Err(_) => {
                let Some(n) = number_word(prev) else { continue };
                // "twenty five" → 25.
                let tens = i
                    .checked_sub(2)
                    .map(|j| words[j])
                    .and_then(number_word)
                    .filter(|t| *t >= 20.0 && t % 10.0 == 0.0);
                if n < 10.0 { n + tens.unwrap_or(0.0) } else { n }
            }
        };
        return Some(n * factor);
    }
    None
}

fn number_word(w: &str) -> Option<f64> {
    Some(match w {
        "a" | "an" | "one" => 1.0,
        "two" => 2.0,
        "three" => 3.0,
        "four" => 4.0,
        "five" => 5.0,
        "six" => 6.0,
        "seven" => 7.0,
        "eight" => 8.0,
        "nine" => 9.0,
        "ten" => 10.0,
        "eleven" => 11.0,
        "twelve" => 12.0,
        "fifteen" => 15.0,
        "twenty" => 20.0,
        "thirty" => 30.0,
        "forty" => 40.0,
        "fifty" => 50.0,
        "sixty" => 60.0,
        "ninety" => 90.0,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn fixes_common_mishearings() {
        use super::fix_heard;
        assert_eq!(fix_heard("scrawl down"), "scroll down");
        assert_eq!(fix_heard("turn on blue tooth"), "turn on bluetooth");
        assert_eq!(
            fix_heard("open note pad and type hi"),
            "open notepad and type hi"
        );
        assert_eq!(fix_heard("Open Chrome"), "Open Chrome");
        assert_eq!(
            fix_heard("click on the magnify glass"),
            "click on the magnifying glass"
        );
        assert!(super::parse("Scrawl down").is_some());
    }

    use super::*;

    fn tool_of(u: &str) -> (&'static str, Value) {
        match parse(u) {
            Some(Intent::Tool { name, args }) => (name, args),
            other => panic!("{u:?} → {other:?}"),
        }
    }

    #[test]
    fn interrupts() {
        for u in ["stop", "Stop!", "never mind", "Hey Neo, cancel", "be quiet"] {
            assert_eq!(parse(u), Some(Intent::Cancel), "{u}");
        }
        assert_eq!(parse("undo that"), Some(Intent::Undo));
    }

    #[test]
    fn open_apps() {
        assert_eq!(
            tool_of("Open Chrome"),
            ("apps.open", json!({"name": "chrome"}))
        );
        assert_eq!(
            tool_of("hey neo, could you please launch VS Code?"),
            ("apps.open", json!({"name": "vs code"}))
        );
        assert_eq!(
            tool_of("start spotify"),
            ("apps.open", json!({"name": "spotify"}))
        );
        assert_eq!(
            parse("open the pod bay doors"),
            None,
            "unknown apps go to the LLM"
        );
        assert_eq!(parse("start a new paragraph about rust"), None);
    }

    #[test]
    fn timers() {
        assert_eq!(
            tool_of("Set a 20-minute timer"),
            ("timer.set", json!({"minutes": 20.0}))
        );
        assert_eq!(
            tool_of("set a timer for twenty five minutes"),
            ("timer.set", json!({"minutes": 25.0}))
        );
        assert_eq!(
            tool_of("timer for half an hour"),
            ("timer.set", json!({"minutes": 30.0}))
        );
        assert_eq!(
            tool_of("5 min timer for tea"),
            ("timer.set", json!({"minutes": 5.0, "label": "tea"}))
        );
        assert_eq!(
            tool_of("set a timer for 90 seconds"),
            ("timer.set", json!({"minutes": 1.5}))
        );
        assert_eq!(parse("how long is left on my timer"), None);
        assert_eq!(parse("set a timer"), None, "no duration: let the LLM ask");
    }

    #[test]
    fn reminders() {
        assert_eq!(
            tool_of("Remind me at 6 pm to call Dad"),
            ("reminder.add", json!({"text": "call Dad", "at": "6 pm"}))
        );
        assert_eq!(
            tool_of("remind me to call Dad at 6:30pm"),
            ("reminder.add", json!({"text": "call Dad", "at": "6:30pm"}))
        );
        assert_eq!(
            tool_of("remind me in 10 minutes to stretch"),
            (
                "reminder.add",
                json!({"text": "stretch", "in_minutes": 10.0})
            )
        );
        assert_eq!(parse("remind me to buy milk at the store"), None);
    }

    #[test]
    fn repeating_reminders() {
        for (t, text, at, repeat) in [
            (
                "Remind me every day at 9 am to take Aspirin",
                "take Aspirin",
                "9 am",
                "every day",
            ),
            (
                "remind me to call Mom every Sunday at 6:30 pm",
                "call Mom",
                "6:30 pm",
                "every sunday",
            ),
            (
                "remind me every morning at 8 to stretch",
                "stretch",
                "8 am",
                "every morning",
            ),
        ] {
            assert_eq!(
                tool_of(t),
                (
                    "reminder.add",
                    json!({"text": text, "at": at, "repeat": repeat})
                ),
                "{t}"
            );
        }
        assert_eq!(
            tool_of("stop reminding me to take aspirin"),
            ("reminder.cancel", json!({"text": "take aspirin"}))
        );
        // "on" that isn't a day stays part of the text; "at 9" could be morning or evening.
        assert_eq!(
            tool_of("remind me to put the light on at 6 pm"),
            (
                "reminder.add",
                json!({"text": "put the light on", "at": "6 pm"})
            )
        );
        assert_eq!(parse("remind me every day at 9 to take aspirin"), None);
    }

    #[test]
    fn a_reminder_with_the_time_last() {
        assert_eq!(
            tool_of("Remind me to call Mom in ten minutes."),
            (
                "reminder.add",
                json!({"text": "call Mom", "in_minutes": 10.0})
            )
        );
        assert_eq!(parse("remind me to look in the minute book"), None);
    }

    #[test]
    fn a_page_name_with_and_is_one_request() {
        let (tool, args) = tool_of("in settings choose the bluetooth and devices option");
        assert_eq!(
            (tool, &args["name"]),
            ("ui.click", &json!("bluetooth and devices"))
        );
        assert!(matches!(
            parse("click apps and scroll down"),
            Some(Intent::Steps(s)) if s.len() == 2
        ));
        let (_, args) = tool_of("remember that I like tea and coffee");
        assert_eq!(args["value"], "I like tea and coffee");
        assert!(matches!(
            parse("remember that I like tea and open chrome"),
            Some(Intent::Steps(s)) if s[0].1["value"] == "I like tea"
        ));
    }

    #[test]
    fn remember_that_is_always_saved() {
        for (said, key, value) in [
            (
                "remember that my locker code is on the blue sticky note",
                "locker_code",
                "on the blue sticky note",
            ),
            (
                "Please remember that my manager is Priya.",
                "manager",
                "Priya",
            ),
            (
                "Remember my sister's birthday is 4 May",
                "sister_birthday",
                "4 May",
            ),
            (
                "remember that I hate mushrooms",
                "hate_mushrooms",
                "I hate mushrooms",
            ),
            (
                "remember that Priya is my manager",
                "priya",
                "Priya is my manager",
            ),
        ] {
            assert_eq!(
                tool_of(said),
                ("memory.remember", json!({"key": key, "value": value})),
                "{said}"
            );
        }
        for said in [
            "do you remember my dentist's name",
            "do you remember that film",
            "remember when we talked about rain",
        ] {
            assert_eq!(parse(said), None, "{said}");
        }
    }

    #[test]
    fn misc() {
        assert_eq!(tool_of("what time is it?"), ("time.now", json!({})));
        assert_eq!(
            tool_of("Call me Boss"),
            (
                "memory.remember",
                json!({"key": "preferred_name", "value": "Boss"})
            )
        );
        assert_eq!(parse("what's the weather like in the movie"), None);
        assert_eq!(parse("my wifi is really slow today"), None);
        assert_eq!(parse("click here"), None);
        assert_eq!(
            tool_of("can you tap on those three dots at the top right to see more").1["name"],
            "three dots"
        );
        assert_eq!(
            tool_of("could you switch the bluetooth on for me").0,
            "radio.set"
        );
        // Wake word in front of a reminder text that ends like a courtesy.
        assert_eq!(tool_of("Type this is for me").1["text"], "this is for me");
        assert_eq!(parse("what does a mouse click do"), None);
        assert_eq!(parse("back to the future soundtrack"), None);
        assert_eq!(parse("how do I connect a bluetooth speaker"), None);
        assert_eq!(parse("what's the weather app called"), None);
        assert_eq!(parse(""), None);
    }

    #[test]
    fn fast_enough() {
        // Best of three: the other tests share the processor.
        let once = || {
            let t = std::time::Instant::now();
            for _ in 0..1000 {
                parse("hey neo, remind me to call Dad at 6:30pm");
            }
            t.elapsed().as_millis()
        };
        assert!(
            (0..3).any(|_| once() < 200),
            "T0 must stay far under 20 ms per call"
        );
    }

    #[test]
    fn pc_commands_skip_the_model() {
        for (u, name, args) in [
            ("Pause.", "media.control", json!({"action": "pause"})),
            ("next song", "media.control", json!({"action": "next"})),
            (
                "Hey Neo, skip this song please",
                "media.control",
                json!({"action": "next"}),
            ),
            (
                "Resume the music.",
                "media.control",
                json!({"action": "play"}),
            ),
            ("What's playing?", "media.now", json!({})),
            ("Mute.", "volume.set", json!({"action": "mute"})),
            ("Take a screenshot.", "screen.capture", json!({})),
            ("Take a picture", "camera.capture", json!({})),
            (
                "What do you see?",
                "vision.look",
                json!({"source": "camera"}),
            ),
            (
                "Close the camera.",
                "window.close",
                json!({"target": "camera"}),
            ),
            ("close chrome", "window.close", json!({"target": "chrome"})),
            ("What's the sound level?", "volume.get", json!({})),
            ("What's the volume right now?", "volume.get", json!({})),
            (
                "Volume 30",
                "volume.set",
                json!({"action": "set", "value": 30}),
            ),
            (
                "Set the volume to 45 percent.",
                "volume.set",
                json!({"action": "set", "value": 45}),
            ),
            (
                "volume fifty",
                "volume.set",
                json!({"action": "set", "value": 50}),
            ),
            ("Turn it up", "volume.set", json!({"action": "up"})),
            ("Lock the PC.", "system.lock", json!({})),
            (
                "Minimize everything.",
                "window.control",
                json!({"action": "minimize_all"}),
            ),
            (
                "Switch to Chrome.",
                "window.control",
                json!({"action": "focus", "target": "chrome"}),
            ),
            ("How much battery is left?", "system.status", json!({})),
            (
                "Reduce the screen brightness.",
                "brightness.set",
                json!({"action": "down"}),
            ),
            (
                "make the brightness a bit lower",
                "brightness.set",
                json!({"action": "down"}),
            ),
            (
                "Increase brightness please",
                "brightness.set",
                json!({"action": "up"}),
            ),
            (
                "set brightness to 30%",
                "brightness.set",
                json!({"action": "set", "value": 30}),
            ),
            (
                "Open the camera.",
                "apps.open",
                json!({"name": "the camera"}),
            ),
        ] {
            assert_eq!(tool_of(u), (name, args), "{u}");
        }
        // Not ours: stays with the model (or the interrupt detector).
        for u in [
            "type of music do you like",
            "type is a keyword in rust",
            "volume 300",
            "switch to the other tab",
            "pause the download",
            "next week",
        ] {
            assert!(!matches!(parse(u), Some(Intent::Tool { .. })), "{u}");
        }
        assert_eq!(parse("stop"), Some(Intent::Cancel));
    }
}
