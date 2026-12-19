//! Many ways of saying the same thing. People say "fire up chrome", "i want you to open chrome"
//! and "chrome kholo"; the rules elsewhere know "open chrome". This file turns the first kind into
//! the second, and is asked only when the rules did not understand the words as they were.
//!
//! It must stay certain: a rewording is made only when every word is accounted for. Everything
//! listed in `eval/phrasings.txt` is checked by `tests/phrasings.rs`.

use std::collections::HashMap;
use std::sync::LazyLock;

use serde_json::{Value, json};

use crate::intent::Intent;

/// What to try instead: other words for the rules, or the action itself.
pub enum Way {
    Say(String),
    Do(Intent),
}

/// `s` without the prefix `p`, whatever the capitals.
fn pre<'a>(s: &'a str, p: &str) -> Option<&'a str> {
    s.get(..p.len())
        .filter(|h| h.eq_ignore_ascii_case(p))
        .map(|_| &s[p.len()..])
}

fn post<'a>(s: &'a str, p: &str) -> Option<&'a str> {
    let at = s.len().checked_sub(p.len())?;
    s.get(at..)
        .filter(|t| t.eq_ignore_ascii_case(p))
        .map(|_| &s[..at])
}

fn pre_any<'a>(s: &'a str, ps: &[&str]) -> Option<&'a str> {
    ps.iter().find_map(|p| pre(s, p))
}

fn post_any<'a>(s: &'a str, ps: &[&str]) -> Option<&'a str> {
    ps.iter().find_map(|p| post(s, p))
}

// ---------------------------------------------------------------- whole phrases

/// (what the rules know, other ways to say it). In a pattern "(a|b)" is a choice and "[a|b]" may
/// be left out. "the", "my", "a", "please" and "a bit" never matter, so they are not written.
const PHRASES: &[(&str, &[&str])] = &[
    (
        "pause the music",
        &[
            "(pause|stop|hold|halt) [playing] (it|music|song|songs|video|audio|playback|track|movie|player|youtube|spotify)",
            "(pause|stop) [playing] (this|current) (song|video|music|track|movie)",
            "pause (this|that|now)",
            "stop playing [it|music|song|video]",
            "(music|song|gaana|video) (band|stop|pause|roko) [karo|kar do]",
            "gaana (roko|rok do)",
        ],
    ),
    (
        "resume the music",
        &[
            "(resume|continue|unpause) [playing] (it|music|song|songs|video|audio|playback|track|movie)",
            "(resume|continue) playing",
            "(keep|start|go on|carry on) playing [music|song|video]",
            "play (music|song|video|it) again",
            "start music",
            "(music|gaana) (chalao|bajao|play karo)",
        ],
    ),
    (
        "next song",
        &[
            "(next|skip) [this|current] (one|video|track|song|music)",
            "i (don't|do not) like this [song|one|video] [skip it|next|change it|play next|skip]",
            "(skip|go|move|change|jump) [on] to next (song|track|video|one)",
            "change [this|current] (song|track|music|video)",
            "play next (song|track|video|one)",
            "play (something else|another song|different song|another one)",
            "(next|agla) gaana [chalao|bajao]",
            "gaana (badlo|change karo)",
        ],
    ),
    (
        "previous song",
        &[
            "(previous|last) (one|video|track|song)",
            "(go|skip|move) [back] to (previous|last) (song|track|video)",
            "play (previous|last) (song|track|video) [again]",
            "(go back|back) (one|1) (song|track)",
            "pichla gaana [chalao|bajao]",
        ],
    ),
    (
        "what song is this",
        &[
            "(what|which) (song|music|track) (is|am i) [this|it|playing|listening to] [now|right now]",
            "what's [this] (song|music|track) [playing|called]",
            "what's name of [this] (song|track|music)",
            "what (is|was) [this] (song|track|music) [called|playing]",
            "who (sings|is singing|sang|made) this [song]",
            "name of this song",
            "tell me [name of] this song",
        ],
    ),
    (
        "what time is it",
        &[
            "(what's|what is|whats) [current] (time|date) [now|right now|today|currently]",
            "(what's|what is|whats) today's date",
            "what (time|date|day) is it [now|right now|today|currently]",
            "(what|which) day is [it] today",
            "(what's|what is|whats) day [today]",
            "tell me what (day|date) it is [today]",
            "(what|which) day [of week] is it [today]",
            "(tell|give|show) me [current|today's] (time|date|day) [now|today]",
            "do you (know|have) [what] time [is it|it is]",
            "(know|check|tell) [current] (time|date)",
            "tell me what time it is [now]",
            "(current|today's) (time|date)",
            "(time|date) (now|today|right now)",
            "(time|samay|kitne) (kya|baje) (hua|hai|hain) [hai|hain]",
            "kitna time hua [hai]",
            "kitne baje hain",
        ],
    ),
    (
        "take a screenshot",
        &[
            "(take|grab|get|capture|make|snap|do|save|click) [me] [another|one] (screenshot|screen shot|screenshots|screengrab|screen grab|snapshot) [now]",
            "(take|grab|get|capture|make|snap|do|save|click) [me] [another|one] (screenshot|screen shot|screengrab|snapshot) of [whole|entire|full] (screen|desktop|pc|computer|display) [now]",
            "(take|grab|get|capture|click) (picture|photo|image|pic) of [whole|entire] (screen|desktop|display)",
            "capture [whole|entire|full] (screen|desktop|display)",
            "i (need|want) screenshot",
            "screenshot (lo|le lo|karo|now|this|it|this page)",
            "(take|grab|get) quick (screenshot|screen shot)",
        ],
    ),
    (
        "lock the pc",
        &[
            "(lock|lock up|lock down) (pc|computer|laptop|screen|windows|system|machine|it|desktop|device) [now]",
            "lock this (pc|computer|laptop|screen|system|machine|device) [now]",
            "(pc|computer|laptop|screen) lock [karo|kar do]",
        ],
    ),
    (
        "battery level",
        &[
            "(what's|what is|check|show|tell me|show me|get) [current|laptop|laptop's|pc] (battery|charge) [level|percentage|percent|status|left|life|remaining]",
            "[laptop|laptop's] (battery|charge) (percentage|percent|status|left|life|remaining|level|kitni hai)",
            "how much (battery|charge|power) [percentage|percent] [is|do i have|have i got|does it have|does laptop have] [left|remaining|there]",
            "(is|what about) [laptop|pc|computer|it|battery] (charging|plugged in|charged) [now]",
            "battery kitni (hai|bachi hai)",
            "how long will battery last",
            "(how's|how is) [laptop|laptop's] battery [doing|looking]",
            "(what's|what is) [laptop|laptop's] battery at",
            "(am i|is it) plugged in",
            "do i have enough (battery|charge)",
        ],
    ),
    (
        "minimize this window",
        &[
            "(minimize|minimise|hide|shrink|lower) (this|it|window|current window|this window|app|this app)",
            "make [this|current] window (small|smaller|tiny)",
            "make this (small|smaller)",
            "(put|send) [this] window (down|away)",
        ],
    ),
    (
        "maximize this window",
        &[
            "(maximize|maximise|enlarge|expand) (this|it|window|current window|this window|app|this app)",
            "make [this|current] window (big|bigger|large|larger|full size|full|maximum)",
            "make this (big|bigger|full size)",
            "(fill|use) [whole|entire|full] screen",
        ],
    ),
    (
        "show the desktop",
        &[
            "(show|go to|take me to|open|show me|get to|go back to|see|view|clear) desktop",
            "desktop (dikhao|par jao)",
            "hide (everything|all windows|all apps)",
        ],
    ),
    (
        "scroll down",
        &[
            "(scroll|move|page|go) (down|lower|downwards|neeche|niche) [more|further|again|page|some more|karo]",
            "(scroll|move|go) (further|little|slightly|some more|more) down",
            "(scroll|move|go) down this page",
            "(keep scrolling|scroll more|scroll|scroll further|scroll again)",
            "neeche (jao|karo|scroll karo)",
        ],
    ),
    (
        "scroll up",
        &[
            "(scroll|move|page) (up|higher|upwards|upar) [more|further|again|page|some more|karo]",
            "(scroll|move) (further|little|slightly|some more|more|back) up",
            "(scroll|move|go) up this page",
            "upar (jao|karo|scroll karo)",
        ],
    ),
    (
        "go back",
        &[
            "(take|bring) me back",
            "(go|take me|navigate|move) [back] to (previous|last|earlier) (page|screen|website|site)",
            "back to (previous|last) (page|screen|website|site)",
            "(go|move) (back|backwards) [again|once|page|one page|one step|one screen]",
            "(previous|last) (page|screen)",
            "(peeche|wapas|piche) jao",
        ],
    ),
    (
        "go forward",
        &[
            "(go|move|navigate|take me) (forward|forwards) [again|once|page|one page|one step]",
            "(go|take me) to next page",
            "aage jao",
        ],
    ),
    (
        "open a new tab",
        &[
            "(open|create|start|make|add|give me|get me|launch) [up] [another|one more|one] new tab",
            "(open|create|start|make|add|give me|get me) (another|one more|fresh|blank|empty) tab",
            "naya tab [kholo]",
        ],
    ),
    (
        "close this tab",
        &[
            "(close|shut|exit|kill|end|get rid of|quit) [down] [this|current|active|open] tab",
            "tab band karo",
        ],
    ),
    (
        "refresh the page",
        &[
            "(refresh|reload) [this|it|page|site|website|webpage|tab|this page|this site|this tab|current page] [again]",
            "load page again",
        ],
    ),
    (
        "save it",
        &[
            "save [this|it|work|changes|file|document|page|everything|this file|this document|all changes] [now]",
        ],
    ),
    (
        "unmute",
        &[
            "(bring|turn|put) back (sound|audio)",
            "(bring|give) me sound back",
        ],
    ),
    (
        "volume up",
        &[
            "i (need|want) it louder",
            "speak up",
            "turn up (music|song|video|tv)",
            "(louder|speak louder|more volume|more sound|turn it up|turn up)",
            "(make|turn) (it|this|that|music|song|video) (louder|up)",
            "(i|we) (can't|cannot|can not|cant) hear (it|anything|this|that|music|song|video|sound) [properly|clearly|well]",
            "[it's|it is|sound is|volume is|that's] (too|very|so) (quiet|low|soft)",
            "awaaz (badhao|badha do|tez karo|zyada karo)",
        ],
    ),
    (
        "volume down",
        &[
            "i (need|want) it quieter",
            "make [it|this|music|sound] less loud",
            "turn down (music|song|video|tv)",
            "(quieter|softer|less volume|less sound|turn it down|turn down)",
            "(make|turn) (it|this|that|music|song|video) (quieter|softer|down|lower)",
            "[it's|it is|sound is|volume is|that's|music is] (too|very|so) loud",
            "awaaz (kam karo|kam kar do|dheere karo|ghatao)",
        ],
    ),
    (
        "brightness up",
        &[
            "(brighter|more brightness|more light)",
            "[it's|it is|screen is|display is] (too|very|so) (dark|dim)",
            "i (can't|cannot|cant) see screen [properly|clearly|well]",
        ],
    ),
    (
        "brightness down",
        &[
            "(darker|dimmer|less brightness|less light)",
            "[it's|it is|screen is|display is] (too|very|so) bright",
            "screen is hurting eyes",
            "make [it|screen|display] less bright",
        ],
    ),
    (
        "turn on dark mode",
        &[
            "(make|put|set|turn) [it|pc|windows|screen|everything] [to|in|into] dark mode",
            "(use|i want|want|give me|start|go to|go into|go) dark (mode|theme)",
            "dark (mode|theme) (karo|kar do|chalu karo)",
            "make (windows|it|everything) dark",
        ],
    ),
    (
        "turn off dark mode",
        &[
            "(make|put|set|turn) [it|pc|windows|screen|everything] [to|in|into] light mode",
            "(use|i want|want|give me|start|go to|go into|go) light (mode|theme)",
            "(stop|exit|leave) dark (mode|theme)",
        ],
    ),
    (
        "take a photo",
        &[
            "(take|click|snap|capture|get|shoot) [me|one|another] (photo|picture|pic|selfie|photograph) [of me|of us|now|with camera|with webcam|from camera]",
            "(photo|selfie|picture) (lo|khicho|kheecho|le lo)",
        ],
    ),
    (
        "what's the weather",
        &[
            "(will|is) it (going to|gonna) rain",
            "(do|will) i need (umbrella|raincoat|jacket) [outside|today]",
            "(should i take|do i take) umbrella",
            "mausam (kaisa hai|kya hai)",
            "(how is|what is|what's|how's) it [like] outside",
        ],
    ),
    (
        "what lists do i have",
        &["(show|read|tell) [me] [all] lists", "which lists do i have"],
    ),
];

/// Every phrase a pattern stands for.
fn expand(p: &str) -> Vec<String> {
    let Some(at) = p.find(['(', '[']) else {
        return vec![p.to_string()];
    };
    let close = if p.as_bytes()[at] == b'(' { ')' } else { ']' };
    let end = at + p[at..].find(close).expect("bracket is closed");
    let mut choices: Vec<&str> = p[at + 1..end].split('|').collect();
    if close == ']' {
        choices.push("");
    }
    let rest = expand(&p[end + 1..]);
    choices
        .iter()
        .flat_map(|c| rest.iter().map(move |r| format!("{}{c}{r}", &p[..at])))
        .collect()
}

/// Lower case, without the words that never change what is asked.
fn squash(s: &str) -> String {
    let t = format!(" {s}")
        .to_lowercase()
        .replace(" a little bit", "")
        .replace(" a bit", "")
        .replace(" a little", "");
    t.split(|c: char| c.is_whitespace() || c == ',')
        .filter(|w| !matches!(*w, "" | "the" | "my" | "a" | "an" | "please"))
        .collect::<Vec<_>>()
        .join(" ")
}

static KNOWN: LazyLock<HashMap<String, &'static str>> = LazyLock::new(|| {
    let mut m = HashMap::new();
    for (canon, patterns) in PHRASES {
        for phrase in patterns.iter().flat_map(|p| expand(p)) {
            m.entry(squash(&phrase)).or_insert(*canon);
        }
    }
    m
});

/// Builds the table ahead of the first sentence, so that one is as quick as the rest.
pub fn warm() {
    LazyLock::force(&KNOWN);
}

/// Phrases the older rules would take for something else: "click a photo" is not a click.
pub fn first(u: &str) -> Option<&'static str> {
    let k = squash(u);
    let photo = ["photo", "picture", "pic", "selfie", "photograph"];
    let mistaken = pre(&k, "click ").is_some_and(|r| photo.contains(&r))
        || matches!(k.as_str(), "play last song" | "play last track");
    mistaken.then(|| KNOWN.get(&k).copied()).flatten()
}

// ---------------------------------------------------------------- lead and tail words

const LEADS: &[&str] = &[
    "hey neo ",
    "hey ",
    "i'd love to ",
    "let me ",
    "i would love to ",
    "neo ",
    "okay ",
    "ok ",
    "alright ",
    "so ",
    "now ",
    "and ",
    "then ",
    "well ",
    "just ",
    "quickly ",
    "kindly ",
    "please ",
    "maybe ",
    "can you ",
    "could you ",
    "would you ",
    "will you ",
    "can we ",
    "can i get you to ",
    "i want you to ",
    "i'd like you to ",
    "i would like you to ",
    "i need you to ",
    "i want to ",
    "i wanna ",
    "i'd like to ",
    "i would like to ",
    "i need to ",
    "i have to ",
    "i'm trying to ",
    "let's ",
    "lets ",
    "let us ",
    "go ahead and ",
    "go and ",
    "help me to ",
    "help me ",
    "try to ",
    "try and ",
    "you should ",
    "you can ",
    "actually ",
    "also ",
    "quick ",
    "bhai ",
    "yaar ",
    "zara ",
];
const TAILS: &[&str] = &[
    " please",
    " for me",
    " right now",
    " right away",
    " immediately",
    " quickly",
    " now",
    " neo",
    " if you can",
    " real quick",
    " real fast",
    " if possible",
    " would you",
    " will you",
    " can you",
    " thanks",
    " thank you",
    " okay",
    " ok",
    " yaar",
    " bhai",
    " na",
];
/// "would you mind opening chrome"
const DOING: &[(&str, &str)] = &[
    ("opening", "open"),
    ("closing", "close"),
    ("starting", "start"),
    ("launching", "launch"),
    ("playing", "play"),
    ("pausing", "pause"),
    ("stopping", "stop"),
    ("turning", "turn"),
    ("switching", "switch"),
    ("taking", "take"),
    ("setting", "set"),
    ("making", "make"),
    ("showing", "show"),
    ("searching", "search"),
    ("locking", "lock"),
    ("muting", "mute"),
    ("typing", "type"),
    ("adding", "add"),
    ("reminding", "remind"),
    ("increasing", "increase"),
    ("lowering", "lower"),
    ("raising", "raise"),
    ("scrolling", "scroll"),
    ("going", "go"),
];

fn bare(said: &str) -> String {
    let mut s = said
        .trim()
        .trim_end_matches(['.', '!', '?', ' '])
        .replace('’', "'");
    'again: loop {
        let t = s.trim_matches([' ', ',']).to_string();
        for p in ["would you mind ", "do you mind ", "how about ", "mind "] {
            if let Some((w, rest)) = pre(&t, p).and_then(|r| r.split_once(' '))
                && let Some((_, verb)) = DOING.iter().find(|(d, _)| d.eq_ignore_ascii_case(w))
            {
                s = format!("{verb} {rest}");
                continue 'again;
            }
        }
        for p in LEADS {
            // "okay, open chrome"
            if let Some(r) = pre(&t, p).or_else(|| {
                pre(&t, p.trim_end()).and_then(|r| r.strip_prefix(", ").or(r.strip_prefix(',')))
            }) && !r.trim().is_empty()
            {
                s = r.to_string();
                continue 'again;
            }
        }
        // What is written down or typed keeps its own last words.
        let keeps = [
            "type ",
            "write ",
            "note ",
            "remind ",
            "make a note",
            "take a note",
        ];
        if !keeps.iter().any(|k| pre(&t, k).is_some())
            && let Some(r) = post_any(&t, TAILS).filter(|r| !r.trim().is_empty())
        {
            s = r.to_string();
            continue 'again;
        }
        return t;
    }
}

// ---------------------------------------------------------------- apps and websites

/// "the chrome browser" → "open chrome" or a website's own words, if Neo knows the name.
fn named(s: &str) -> Option<(String, bool)> {
    let mut n = s.trim().to_lowercase();
    for p in [
        "up ", "the ", "my ", "a ", "an ", "new ", "windows ", "app ",
    ] {
        if let Some(r) = n.strip_prefix(p) {
            n = r.to_string();
        }
    }
    for e in [
        " for me",
        " app",
        " application",
        " browser",
        " window",
        " program",
        " software",
        " website",
        " web site",
        " site",
        " page",
        " homepage",
        " on chrome",
        " in chrome",
        " in the browser",
        " on the browser",
    ] {
        if let Some(r) = n.strip_suffix(e) {
            n = r.to_string();
        }
    }
    let n = n.trim().to_string();
    if neo_skills::builtin::system::resolve_app(&n).is_some() {
        return Some((n, true));
    }
    neo_skills::builtin::web::known_site(&n).map(|_| (n, false))
}

fn opening(t: &str) -> Option<Way> {
    let app = pre_any(
        t,
        &[
            "open up ",
            "open ",
            "run ",
            "fire up ",
            "start up ",
            "start ",
            "boot up ",
            "boot ",
            "load up ",
            "load ",
            "pull up ",
            "bring up ",
            "launch ",
            "get me to ",
            "bring me to ",
            "get me ",
            "i need ",
            "i want ",
            "give me ",
            "show me ",
            "switch on ",
            "turn on ",
            "begin ",
            "execute ",
            "navigate to ",
            "head to ",
            "head over to ",
            "jump to ",
            "go on ",
            "go to ",
            "go over to ",
            "take me to ",
            "visit ",
            "use ",
            "view ",
            "kholo ",
            "chalao ",
        ],
    )
    .or_else(|| {
        post_any(
            t,
            &[
                " kholo",
                " khol do",
                " kholna",
                " open karo",
                " open kar do",
                " start karo",
                " chalu karo",
                " chalao",
                " open it",
                " ko kholo",
                " ko open karo",
            ],
        )
    })
    .or_else(|| {
        pre_any(
            t,
            &[
                "get ",
                "bring ",
                "pull ",
                "put ",
                "i need ",
                "i want ",
                "i think i need ",
            ],
        )
        .and_then(|r| {
            post_any(
                r,
                &[" open", " running", " started", " up", " on", " going"],
            )
        })
    })
    // Just the name: only those that are nothing else in a sentence.
    .or_else(|| {
        [
            "chrome",
            "google chrome",
            "notepad",
            "calculator",
            "the calculator",
            "spotify",
            "play spotify",
            "youtube",
            "gmail",
        ]
        .contains(&t.to_lowercase().as_str())
        .then_some(t)
    })?;
    let app = pre(app, "play ").unwrap_or(app);
    let (name, _) = named(app)?;
    Some(Way::Say(format!("open {name}")))
}

fn closing(t: &str) -> Option<Way> {
    let app = pre(t, "i'm done with ")
        .map(|r| post_any(r, &[" close it", ", close it", " so close it"]).unwrap_or(r))
        .or_else(|| {
            pre_any(
                t,
                &[
                    "close down ",
                    "close out ",
                    "close ",
                    "shut down ",
                    "shut ",
                    "quit ",
                    "exit ",
                    "end ",
                    "kill ",
                    "terminate ",
                    "get rid of ",
                    "get out of ",
                    "leave ",
                    "stop ",
                    "turn off ",
                    "switch off ",
                ],
            )
        })
        .or_else(|| {
            post_any(
                t,
                &[
                    " band karo",
                    " band kar do",
                    " ko band karo",
                    " close karo",
                    " close kar do",
                    " hatao",
                ],
            )
        })?;
    // Only apps: there is no window to close for a website.
    let app = post_any(app, &[" down", " off", " completely"]).unwrap_or(app);
    let (name, true) = named(app)? else {
        return None;
    };
    Some(Way::Do(Intent::Tool {
        name: "window.close",
        args: json!({ "target": name }),
    }))
}

// ---------------------------------------------------------------- YouTube

/// What to open for "play a video from the X channel", "watch X on youtube", "the song X".
/// `inside` is true right after "open youtube and ...", when "play X" can only mean there.
pub fn youtube(said: &str, inside: bool) -> Option<Value> {
    let t = bare(said);
    let mut low = t.to_lowercase();
    if low.len() != t.len() {
        low = t.to_ascii_lowercase();
    }
    let mut q = low.as_str();
    let mut on = inside;
    if let Some(r) = post_any(
        q,
        &[
            " on youtube",
            " from youtube",
            " in youtube",
            " on you tube",
            " on youtube.com",
        ],
    ) {
        (q, on) = (r, true);
    }
    for p in [
        "on youtube ",
        "in youtube ",
        "open youtube ",
        "go to youtube ",
        "start youtube ",
    ] {
        if let Some(r) = pre(q, p)
            && pre_any(
                r,
                &[
                    "play ", "search ", "watch ", "find ", "put on ", "look up ", "for ",
                ],
            )
            .is_some()
        {
            (q, on) = (r.strip_prefix("for ").map_or(r, |_| r), true);
        }
    }
    if on && let Some(r) = pre(q, "for ") {
        q = r;
        return (!q.is_empty()).then(|| json!({ "site": "youtube", "query": q }));
    }
    let search = |q: &str| Some(json!({ "site": "youtube", "query": q }));
    // "youtube cats", "search youtube for cats", "open youtube for cats"
    if let Some(r) = pre_any(
        q,
        &[
            "youtube search for ",
            "youtube search ",
            "search youtube for ",
            "search on youtube for ",
            "look on youtube for ",
            "youtube for ",
        ],
    ) {
        return (!r.is_empty()).then(|| search(r)).flatten();
    }
    if let Some(r) = pre(q, "youtube ") {
        let first = r.split_whitespace().next()?;
        let talk = [
            "is", "was", "has", "can", "does", "did", "will", "and", "or", "app", "kholo",
            "chalao", "open", "close", "band", "premium", "ko", "on", "off",
        ];
        return (r.split_whitespace().count() <= 4 && !talk.contains(&first))
            .then(|| search(r))
            .flatten();
    }
    const WATCH: &[&str] = &[
        "play me ",
        "play ",
        "watch ",
        "put on ",
        "start playing ",
        "start ",
        "listen to ",
        "hear ",
        "stream ",
        "see ",
    ];
    const FIND: &[&str] = &[
        "search for ",
        "search ",
        "find me ",
        "find ",
        "look up ",
        "look for ",
        "show me ",
        "show ",
        "open up ",
        "open ",
        "go to ",
        "take me to ",
        "visit ",
        "pull up ",
        "bring up ",
        "type ",
    ];
    let (rest, watch) = match pre_any(q, WATCH) {
        Some(r) => (r, true),
        None => (pre_any(q, FIND)?, false),
    };
    let mut rest = rest.trim();
    if !on && pre(q, "see ").is_some() {
        return None;
    }
    let made = |q: &str, channel: bool, play: bool| {
        let q = q.trim();
        let q = q.strip_prefix("the ").unwrap_or(q).trim();
        let empty = matches!(
            q,
            "" | "it"
                | "this"
                | "that"
                | "me"
                | "you"
                | "next"
                | "previous"
                | "last"
                | "my"
                | "a"
                | "some"
                | "another"
                | "youtube"
                | "this one"
                | "that one"
                | "new"
                | "general"
                | "first"
        );
        if empty || q.split_whitespace().count() > 12 {
            return None;
        }
        let mut a = json!({ "site": "youtube", "query": q });
        if channel {
            a["channel"] = true.into();
        }
        if play {
            a["play"] = true.into();
        }
        Some(a)
    };
    // "the latest video from", "some videos of"
    let mut plain = rest;
    let mut newest = false;
    loop {
        let before = plain;
        for w in [
            "a ", "an ", "the ", "some ", "any ", "one ", "me ", "random ",
        ] {
            plain = plain.strip_prefix(w).unwrap_or(plain);
        }
        for w in [
            "latest ",
            "newest ",
            "new ",
            "recent ",
            "most recent ",
            "last ",
        ] {
            if let Some(r) = plain.strip_prefix(w) {
                (plain, newest) = (r, true);
            }
        }
        if plain == before {
            break;
        }
    }
    if let Some(r) = pre_any(
        plain,
        &[
            "videos ",
            "video ",
            "songs ",
            "song ",
            "episodes ",
            "episode ",
        ],
    ) {
        let song = plain.starts_with("song");
        if let Some(of) = pre_any(r, &["of ", "from ", "by ", "on "]) {
            let who = of.trim();
            if let Some(c) = channel_name(who) {
                return made(c, true, true);
            }
            // "the latest video of X" names who made it; "the video of X" may name the song.
            return made(who, newest && !song, watch || newest);
        }
        if let Some(x) = pre_any(r, &["called ", "named ", "about "]).or(song.then_some(r)) {
            return made(x, false, true);
        }
    }
    if let Some(c) = channel_name(plain) {
        // "open the X channel" shows it; "play the X channel" starts its newest video.
        return made(c, true, watch);
    }
    if let Some(x) = post_any(
        plain,
        &[" videos", " video", " song", " songs", " music video"],
    ) && (on || watch)
    {
        return made(
            if newest { plain } else { x },
            false,
            watch && !plain.ends_with("videos") || watch,
        );
    }
    if on {
        return made(rest, false, watch);
    }
    // "listen to Despacito": a name, not "listen to me" or "listen to music".
    if let Some(x) = pre(q, "listen to ") {
        rest = x.trim();
        let other = [
            "me", "my", "music", "some", "this", "that", "the", "what", "him", "her", "them", "us",
            "a", "your", "songs",
        ];
        let first = rest.split_whitespace().next()?;
        return (!other.contains(&first) && rest.split_whitespace().count() <= 6)
            .then(|| made(rest, false, true))
            .flatten();
    }
    None
}

/// "the deshbhakt youtube channel" → "deshbhakt".
fn channel_name(s: &str) -> Option<&str> {
    let s = pre_any(s, &["the ", "a "]).unwrap_or(s);
    let n = if let Some(r) = pre_any(
        s,
        &[
            "channel called ",
            "channel named ",
            "youtube channel called ",
            "youtube channel ",
        ],
    ) {
        r
    } else {
        let r = post_any(s, &[" channel's", " channel"])?;
        post(r, " youtube").unwrap_or(r)
    };
    let n = n.trim();
    (!n.is_empty() && n.split_whitespace().count() <= 6).then_some(n)
}

// ---------------------------------------------------------------- volume and brightness

/// Sentences made only of words about loudness: "pump up the sound", "put the volume at 50".
fn level(t: &str) -> Option<Way> {
    let low = t.to_lowercase().replace('%', " percent");
    let words: Vec<&str> = low.split_whitespace().collect();
    if words.len() > 10 {
        return None;
    }
    let is = |w: &str, of: &[&str]| of.contains(&w);
    const SOUND: &[&str] = &[
        "volume",
        "sound",
        "audio",
        "awaaz",
        "awaz",
        "speaker",
        "speakers",
        "loudness",
        "everything",
    ];
    const LIGHT: &[&str] = &["brightness", "display", "roshni"];
    const FILL: &[&str] = &[
        "the", "my", "a", "bit", "little", "of", "percent", "it", "make", "put", "bring", "turn",
        "change", "set", "to", "at", "pc", "computer", "laptop", "system", "level", "more", "some",
        "karo", "do", "kar", "this", "screen", "music", "slightly", "i", "want", "need", "we",
        "way", "much", "all", "switch", "on", "back", "adjust", "ko", "is",
    ];
    const UP: &[&str] = &[
        "up", "increase", "raise", "louder", "pump", "push", "bump", "crank", "boost", "higher",
        "brighter", "brighten", "badhao", "badha", "tez", "zyada", "amplify",
    ];
    const DOWN: &[&str] = &[
        "down", "decrease", "reduce", "lower", "quieter", "softer", "kam", "dim", "darker",
        "dimmer", "ghatao", "less", "soften", "drop", "darken",
    ];
    const MUTE: &[&str] = &["kill", "cut", "mute", "silence", "off", "silent", "band"];
    let has = |of: &[&str]| words.iter().any(|w| is(w, of));
    let light = has(LIGHT)
        || words.contains(&"screen")
            && has(&["brighter", "brighten", "dim", "darker", "dimmer", "darken"]);
    let sound = has(SOUND)
        || has(&["mute", "unmute"]) && has(&["pc", "computer", "laptop", "system", "music"]);
    if light == sound {
        return None; // neither, or both
    }
    // "half volume", "fifty": one number, anywhere.
    let number = |w: &str| match w {
        "half" | "halfway" => Some(50),
        "full" | "maximum" | "max" => Some(100),
        "minimum" | "lowest" => Some(if light { 10 } else { 5 }),
        _ => w
            .parse::<i64>()
            .ok()
            .or_else(|| crate::commands::number(w))
            .filter(|n| (0..=100).contains(n)),
    };
    let numbers: Vec<i64> = words.iter().filter_map(|w| number(w)).collect();
    let known = |w: &str| {
        is(w, FILL)
            || is(w, SOUND)
            || is(w, LIGHT)
            || is(w, UP)
            || is(w, DOWN)
            || is(w, MUTE)
            || w == "unmute"
            || number(w).is_some()
    };
    if !words.iter().all(|w| known(w)) {
        return None;
    }
    let name = if light {
        "brightness.set"
    } else {
        "volume.set"
    };
    let act = |args: Value| Some(Way::Do(Intent::Tool { name, args }));
    match numbers[..] {
        [n] => {
            // "increase the volume 20" might mean by 20: leave that to the model.
            let moved = has(UP) || has(DOWN);
            return (!moved || has(&["to", "at"]))
                .then(|| act(json!({ "action": "set", "value": n })))
                .flatten();
        }
        [] => {}
        _ => return None,
    }
    if !light {
        if words.contains(&"unmute") || has(&["on"]) && !has(MUTE) && !has(UP) && !has(DOWN) {
            return act(json!({ "action": "unmute" }));
        }
        if has(MUTE) && !has(UP) && !has(DOWN) {
            return act(json!({ "action": "mute" }));
        }
    } else if has(MUTE) {
        return None;
    }
    match (has(UP), has(DOWN)) {
        (true, false) => act(json!({ "action": "up" })),
        (false, true) => act(json!({ "action": "down" })),
        _ => None,
    }
}

// ---------------------------------------------------------------- everything else

/// (how it may start, how the rules want it to start)
const STARTS: &[(&str, &str)] = &[
    // weather: what is left must still be a place or a day, which the weather rule checks
    ("will it rain", "weather"),
    ("is it going to rain", "weather"),
    ("is it gonna rain", "weather"),
    ("is it raining", "weather"),
    ("do i need an umbrella", "weather"),
    ("should i take an umbrella", "weather"),
    ("what's the temperature", "weather"),
    ("what is the temperature", "weather"),
    ("temperature", "weather"),
    ("how hot is it", "weather"),
    ("how cold is it", "weather"),
    ("how warm is it", "weather"),
    ("is it hot", "weather"),
    ("is it cold", "weather"),
    ("is it sunny", "weather"),
    ("weather report", "weather"),
    ("weather update", "weather"),
    ("give me the weather", "weather"),
    ("show me the weather", "weather"),
    ("how will the weather be", "weather"),
    ("what will the weather be like", "weather"),
    ("what will the weather be", "weather"),
    ("will it be hot", "weather"),
    ("will it be cold", "weather"),
    ("will it be warm", "weather"),
    ("will it be sunny", "weather"),
    ("will it be rainy", "weather"),
    ("how's the weather looking", "weather"),
    ("what's the weather going to be like", "weather"),
    ("what's the weather going to be", "weather"),
    ("what's today's weather", "weather today"),
    ("what is today's weather", "weather today"),
    ("tell me today's weather", "weather today"),
    ("today's weather", "weather today"),
    ("current weather", "weather"),
    ("tell me about the weather", "weather"),
    ("set up an alarm ", "set an alarm "),
    ("how is the weather looking", "weather"),
    ("what's the weather looking like", "weather"),
    ("do i need a jacket", "weather"),
    // alarms
    ("wake up at ", "wake me up at "),
    ("get me up at ", "wake me up at "),
    ("i must wake up at ", "wake me up at "),
    ("add an alarm ", "set an alarm "),
    ("add alarm ", "set an alarm "),
    ("give me an alarm ", "set an alarm "),
    ("set my alarm to ", "set an alarm for "),
    ("set my alarm ", "set an alarm "),
    ("set alarm to ", "set an alarm for "),
    ("change my alarm to ", "set an alarm for "),
    // timers
    ("count down from ", "set a timer for "),
    ("count down for ", "set a timer for "),
    ("count down ", "set a timer for "),
    ("countdown for ", "set a timer for "),
    ("countdown ", "set a timer for "),
    ("time me for ", "set a timer for "),
    ("time ", "set a timer for "),
    ("start a countdown for ", "set a timer for "),
    ("start a countdown of ", "set a timer for "),
    ("set a countdown for ", "set a timer for "),
    // reminders
    ("don't let me forget to ", "remind me to "),
    ("do not let me forget to ", "remind me to "),
    ("make sure i remember to ", "remind me to "),
    ("remind me that i need to ", "remind me to "),
    ("remind me that i have to ", "remind me to "),
    ("remind me about ", "remind me to "),
    ("remind me for ", "remind me to "),
    // sums and conversions
    ("solve ", "what is "),
    ("what do you get if you ", ""),
    ("what do i get if i ", ""),
    ("what happens if you ", ""),
    ("find the answer to ", "what is "),
    ("how far is ", "what is "),
    ("how long is ", "what is "),
    ("how heavy is ", "what is "),
    ("how tall is ", "what is "),
    ("how big is ", "what is "),
    // lists
    ("what do i have on ", "what's on "),
    ("what do i have in ", "what's on "),
    ("what all is on ", "what's on "),
    ("open my shopping list", "what's on my shopping list"),
    ("open my to-do list", "what's on my to-do list"),
    ("open my to do list", "what's on my to do list"),
    // files
    ("new folder called ", "create a folder called "),
    ("new folder named ", "create a folder called "),
    ("i want a folder called ", "create a folder called "),
    ("i want a new folder called ", "create a folder called "),
    ("i need a folder called ", "create a folder called "),
    ("give me a folder called ", "create a folder called "),
    ("add a folder called ", "create a folder called "),
    ("add a new folder called ", "create a folder called "),
    // clicking
    ("press on ", "click "),
    ("click on the ", "click "),
];

fn reminding(t: &str) -> Option<Way> {
    let rest = pre_any(
        t,
        &[
            "set a reminder ",
            "set up a reminder ",
            "create a reminder ",
            "add a reminder ",
            "make a reminder ",
            "give me a reminder ",
            "put a reminder ",
            "set reminder ",
            "add reminder ",
            "create reminder ",
            "i need a reminder ",
            "reminder ",
        ],
    );
    if let Some(r) = rest {
        // "for 6 pm to call mom", "in 10 minutes to call mom"
        if let Some(w) = pre_any(r, &["for ", "at "])
            && let Some((when, what)) = w.split_once(" to ")
            && when.chars().any(|c| c.is_ascii_digit())
        {
            return Some(Way::Say(format!("remind me at {when} to {what}")));
        }
        let r = pre_any(r, &["that i have to ", "that i need to ", "about ", "for "])
            .map(|w| format!("to {w}"))
            .unwrap_or_else(|| r.to_string());
        return Some(Way::Say(format!("remind me {r}")));
    }
    // "in 20 minutes remind me to stretch", "at 5 pm, remind me to stretch"
    if let Some(i) = t.to_ascii_lowercase().find(" remind me to ") {
        let when = t[..i].trim_end_matches(',');
        let what = &t[i + " remind me to ".len()..];
        let when = pre(when, "after ").map_or(when.to_string(), |w| format!("in {w}"));
        return pre_any(&when, &["in ", "at "])
            .is_some()
            .then(|| Way::Say(format!("remind me {when} to {what}")));
    }
    // "remind me to stretch after 20 minutes"
    if let Some((what, when)) = pre(t, "remind me to ").and_then(|r| r.rsplit_once(" after "))
        && when.starts_with(|c: char| c.is_ascii_digit())
    {
        return Some(Way::Say(format!("remind me to {what} in {when}")));
    }
    // "call mom at 6 pm, remind me"
    let what = post_any(
        t,
        &[" remind me", " remind me about it", " remind me to do it"],
    )?;
    Some(Way::Say(format!(
        "remind me to {}",
        what.trim_end_matches([',', ' '])
    )))
}

fn noting(t: &str) -> Option<Way> {
    let r = pre_any(
        t,
        &[
            "take a note ",
            "take note ",
            "make a note ",
            "write a note ",
            "add a note ",
            "leave a note ",
            "save a note ",
            "create a note ",
            "note down ",
            "jot down ",
            "write down ",
            "note that ",
            "jot ",
            "keep a note ",
        ],
    )?;
    let that = pre_any(
        r,
        &["that says ", "that ", "saying ", "to ", "about ", ": "],
    )
    .unwrap_or(r)
    .trim();
    let low = that.to_lowercase();
    let first = low.split_whitespace().next()?;
    let vague = matches!(
        low.as_str(),
        "this" | "that" | "it" | "something" | "this down" | "what i say"
    );
    // "make a note in notepad", "take a note on the blackboard"
    if vague || matches!(first, "in" | "on" | "of" | "called" | "named" | "what") {
        return None;
    }
    Some(Way::Do(Intent::Tool {
        name: "notes.add",
        args: json!({ "text": that }),
    }))
}

/// "look up cats": an answer, read aloud. Not a search of this page, this PC or Neo's memory.
fn searching(t: &str) -> Option<Way> {
    let between = pre(t, "look ")
        .and_then(|r| post_any(r, &[" up", " up online"]))
        .filter(|q| !matches!(*q, "me" | "him" | "her" | "them"));
    let q = between.or_else(|| {
        pre_any(
            t,
            &[
                "search the web for ",
                "search the internet for ",
                "search on google for ",
                "search google for ",
                "search online for ",
                "search on the internet for ",
                "search on the web for ",
                "search for ",
                "search up ",
                "search ",
                "look up ",
                "look online for ",
                "do a web search for ",
                "do a google search for ",
                "do a search for ",
                "do a web search on ",
                "do a quick search for ",
                "find information about ",
                "find information on ",
                "find info on ",
                "find info about ",
                "find out about ",
                "google search ",
                "google for ",
                "check online for ",
                "check the internet for ",
                "browse for ",
            ],
        )
    })?;
    let q = post_any(
        q,
        &[
            " online",
            " on the internet",
            " on the web",
            " on google",
            " on internet",
            " in google",
        ],
    )
    .unwrap_or(q)
    .trim();
    let low = q.to_lowercase();
    let first = low.split_whitespace().next()?;
    let here = [
        " file",
        " files",
        " folder",
        " document",
        " on this page",
        " here",
        " on my pc",
        " on my computer",
        " on my screen",
        " in my",
        " in this",
        " in the",
    ];
    if matches!(
        first,
        "your"
            | "me"
            | "him"
            | "her"
            | "them"
            | "us"
            | "you"
            | "at"
            | "to"
            | "and"
            | "my"
            | "this"
            | "that"
            | "it"
            | "these"
            | "here"
            | "in"
            | "on"
            | "for"
            | "through"
            | "something"
            | "files"
            | "bar"
            | "box"
    ) || here.iter().any(|h| low.contains(h))
        || q.len() < 2
    {
        return None;
    }
    Some(Way::Do(Intent::Tool {
        name: "web.search",
        args: json!({ "query": q }),
    }))
}

/// "write hello world": the words themselves. "write a poem" asks Neo to make something up.
fn writing(t: &str) -> Option<Way> {
    let r = pre_any(
        t,
        &[
            "write out ",
            "write in ",
            "write ",
            "type out ",
            "type in ",
            "enter the text ",
            "enter text ",
            "enter the words ",
            "put in the text ",
            "put the text ",
            "insert the text ",
            "type the words ",
            "type the text ",
            "type the word ",
            "write the words ",
            "write the word ",
            "write the text ",
        ],
    )?;
    made_up(r)?;
    // "write hello in the report file" names a place this rule can't find: not words to type.
    let place = [
        "file", "document", "app", "box", "field", "window", "notepad", "word", "page",
    ];
    let low = r.to_lowercase();
    if [" in ", " into ", " on "].iter().any(|j| {
        low.rfind(j).is_some_and(|i| {
            low[i + j.len()..]
                .split_whitespace()
                .last()
                .is_some_and(|w| place.contains(&w))
        })
    }) {
        return None;
    }
    Some(Way::Say(format!("type {r}")))
}

/// "hello world", not "a poem about rain": words to put down as they are.
fn made_up(r: &str) -> Option<()> {
    let low = r.to_lowercase();
    let first = low.split_whitespace().next()?;
    let asks = [
        "a",
        "an",
        "me",
        "my",
        "some",
        "about",
        "the",
        "code",
        "to",
        "in",
        "on",
        "this",
        "that",
        "it",
        "down",
        "something",
        "another",
        "one",
        "two",
        "three",
        "python",
        "sql",
        "down:",
        "for",
        "up",
        "your",
        "with",
        "more",
        "few",
        "short",
        "long",
        "up.",
        "out",
        "better",
        "what",
        "back",
    ];
    if asks.contains(&first) || low.contains(" about ") || low.contains(" list") {
        return None;
    }
    // "type in notepad hello" names the place first; the typing rules have their own say.
    crate::intent::type_app(first).is_none().then_some(())
}

/// "put hello in notepad".
fn putting(t: &str) -> Option<Way> {
    let r = pre_any(
        t,
        &["put ", "enter ", "insert ", "add ", "write down ", "write "],
    )?;
    let low = r.to_ascii_lowercase();
    let (i, j) = [" into the ", " in the ", " into ", " in ", " on ", " to "]
        .iter()
        .find_map(|j| Some((low.rfind(j)?, j.len())))?;
    let app = pre_any(&low[i + j..], &["a new ", "a ", "new "]).unwrap_or(&low[i + j..]);
    let app = post_any(app, &[" file", " document", " window", " app", " page"])
        .unwrap_or(app)
        .trim();
    crate::intent::type_app(app)?;
    made_up(&r[..i])?;
    Some(Way::Say(format!("type {} in {app}", &r[..i])))
}

/// "choose save", "push the save button".
fn pressing(t: &str) -> Option<Way> {
    let r = pre_any(
        t,
        &[
            "push on ",
            "push ",
            "select ",
            "choose ",
            "pick ",
            "press on ",
            "press ",
            "hit ",
            "tap ",
        ],
    )?;
    let r = pre(r, "the ").unwrap_or(r);
    let name = post_any(
        r,
        &[" button", " icon", " option", " link", " tab", " menu"],
    );
    let common = [
        "save",
        "cancel",
        "ok",
        "okay",
        "yes",
        "no",
        "next",
        "submit",
        "send",
        "done",
        "apply",
        "close",
        "finish",
        "continue",
        "login",
        "log in",
        "sign in",
        "download",
        "install",
        "confirm",
        "accept",
        "decline",
        "skip",
        "share",
        "search",
        "menu",
        "settings",
        "save as",
        "don't save",
    ];
    let name = name.or_else(|| common.contains(&r.to_lowercase().as_str()).then_some(r))?;
    let unsure = [
        "best", "right", "correct", "good", "better", "other", "wrong", "same", "easy", "easiest",
        "safest",
    ];
    (!unsure.contains(&name.to_lowercase().as_str())).then(|| Way::Say(format!("click {name}")))
}

fn turning(t: &str) -> Option<Way> {
    let low = squash(t);
    for (device, names) in [
        ("wifi", &["wifi", "wi-fi", "internet"][..]),
        ("bluetooth", &["bluetooth"][..]),
    ] {
        for n in names {
            let on = [
                format!("{n} on karo"),
                format!("{n} chalu karo"),
                format!("{n} on kar do"),
                format!("connect {n}"),
                format!("activate {n}"),
                format!("turn {n} back on"),
                format!("turn on {n} again"),
                format!("put on {n}"),
                format!("turn {n} on"),
                format!("turn on {n}"),
                format!("switch on {n}"),
            ];
            let off = [
                format!("{n} off karo"),
                format!("{n} band karo"),
                format!("{n} off kar do"),
                format!("{n} band kar do"),
                format!("disconnect {n}"),
                format!("deactivate {n}"),
                format!("shut off {n}"),
                format!("turn {n} off"),
                format!("disconnect from {n}"),
                format!("turn off {n}"),
                format!("switch off {n}"),
                format!("kill {n}"),
            ];
            if on.contains(&low) {
                return Some(Way::Say(format!("turn on {device}")));
            }
            if off.contains(&low) {
                return Some(Way::Say(format!("turn off {device}")));
            }
        }
    }
    None
}

fn listing(t: &str) -> Option<Way> {
    if let Some((what, list)) = pre(t, "include ").and_then(|r| r.rsplit_once(" in ")) {
        return Some(Way::Say(format!("add {what} to {list}")));
    }
    // "stick bread on my shopping list"
    if let Some((what, list)) = pre_any(t, &["stick ", "throw ", "pop ", "drop ", "save "])
        .and_then(|r| r.rsplit_once(" on ").or_else(|| r.rsplit_once(" in ")))
        && list.ends_with(" list")
    {
        return Some(Way::Say(format!("add {what} to {list}")));
    }
    // "i need eggs, add it to my shopping list", "we need eggs on the shopping list"
    if let Some(r) = pre_any(
        t,
        &[
            "i need ",
            "we need ",
            "we're out of ",
            "we are out of ",
            "i'm out of ",
        ],
    ) {
        for j in [
            ", add it to ",
            " add it to ",
            " and add it to ",
            ", add them to ",
            " add them to ",
            ", put it on ",
            " put it on ",
            " on ",
        ] {
            if let Some((what, list)) = r.split_once(j)
                && list.ends_with(" list")
            {
                return Some(Way::Say(format!("add {what} to {list}")));
            }
        }
    }
    let low = t.to_ascii_lowercase();
    let i = low.find(" list add ")?;
    let name = pre(&t[..i], "my ").unwrap_or(&t[..i]);
    (name.split_whitespace().count() <= 2).then(|| {
        Way::Say(format!(
            "add {} to my {name} list",
            &t[i + " list add ".len()..]
        ))
    })
}

/// Other ways to understand `said`, best first. Nothing when it is not one Neo is sure of.
pub fn ways(said: &str) -> Vec<Way> {
    let t = bare(said);
    if t.is_empty() || t.len() > 300 {
        return vec![];
    }
    let mut out = Vec::new();
    let phrase = |s: &str| KNOWN.get(&squash(s)).map(|c| Way::Say(c.to_string()));
    // The words as they were, then without "i want you to" and the like.
    out.extend(phrase(said.trim().trim_end_matches(['.', '!', '?'])));
    out.extend(phrase(&t));
    if let Some(a) = youtube(&t, false) {
        out.push(Way::Do(Intent::Tool {
            name: "web.open",
            args: a,
        }));
    }
    out.extend(level(&t));
    out.extend(turning(&t));
    out.extend(reminding(&t));
    out.extend(noting(&t));
    out.extend(listing(&t));
    for s in [said.trim().trim_end_matches(['.', '!', '?']), t.as_str()] {
        for (from, to) in STARTS {
            if let Some(r) = pre(s, from)
                && (from.ends_with(' ') || r.is_empty() || r.starts_with(' '))
            {
                out.push(Way::Say(format!("{to}{r}")));
            }
        }
    }
    // "tell me what 5 plus 3 is", "what does 5 plus 3 equal"
    if let Some(x) =
        pre_any(&t, &["tell me what ", "do you know what "]).and_then(|r| post(r, " is"))
    {
        out.push(Way::Say(format!("what is {x}")));
    }
    if let Some(x) = pre(&t, "what does ")
        .and_then(|r| post_any(r, &[" equal", " equals", " make", " come to", " add up to"]))
    {
        out.push(Way::Say(format!("what is {x}")));
    }
    // "open chrome go to youtube and play X": the website opens the browser itself
    if let Some(r) = pre_any(
        &t,
        &[
            "open chrome ",
            "open google chrome ",
            "open the browser ",
            "open browser ",
        ],
    ) && pre_any(r, &["go to ", "open ", "search ", "and go to "]).is_some()
    {
        out.push(Way::Say(r.to_string()));
    }
    // "mumbai weather"
    if let Some(place) = post_any(&t, &[" weather", " weather today", " weather forecast"])
        && place.split_whitespace().count() <= 2
        && !place.to_lowercase().split_whitespace().any(|w| {
            [
                "nice", "bad", "good", "hot", "cold", "warm", "space", "this", "that", "lovely",
                "great", "terrible", "the", "what", "rainy", "stormy", "crazy", "winter", "summer",
                "i", "like", "love", "hate", "my", "about", "under", "for", "awful", "perfect",
                "any", "no", "how", "is", "check", "show", "get",
            ]
            .contains(&w)
        })
    {
        out.push(Way::Say(format!("weather in {place}")));
    }
    out.extend(opening(&t));
    out.extend(closing(&t));
    out.extend(pressing(&t));
    out.extend(putting(&t));
    out.extend(writing(&t));
    out.extend(searching(&t));
    if !t.eq_ignore_ascii_case(said.trim()) {
        out.push(Way::Say(t));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns_stand_for_every_choice() {
        let mut all = expand("(a|b) [c] d");
        all.sort();
        assert_eq!(all, ["a  d", "a c d", "b  d", "b c d"]);
        assert_eq!(squash("Turn it up a little bit, please"), "turn it up");
        assert!(KNOWN.len() > 1000, "{}", KNOWN.len());
    }

    /// No phrase may be claimed by two different actions.
    #[test]
    fn no_phrase_has_two_meanings() {
        let mut seen: HashMap<String, &str> = HashMap::new();
        for (canon, patterns) in PHRASES {
            for k in patterns.iter().flat_map(|p| expand(p)).map(|p| squash(&p)) {
                let was = seen.insert(k.clone(), canon);
                assert!(
                    was.is_none_or(|w| w == *canon),
                    "{k:?}: {was:?} and {canon:?}"
                );
            }
        }
    }

    /// Each phrase must lead to something the rules really do.
    #[test]
    fn every_phrase_is_understood() {
        for (canon, _) in PHRASES {
            assert!(crate::intent::parse(canon).is_some(), "{canon}");
        }
    }

    #[test]
    fn youtube_plays_or_only_shows() {
        let y = |s: &str| youtube(s, false).unwrap_or(Value::Null);
        assert_eq!(
            y("play a video from the Deshbhakt channel"),
            json!({"site": "youtube", "query": "deshbhakt", "channel": true, "play": true})
        );
        assert_eq!(
            y("open the deshbhakt channel"),
            json!({"site": "youtube", "query": "deshbhakt", "channel": true})
        );
        assert_eq!(
            y("find deshbhakt on youtube"),
            json!({"site": "youtube", "query": "deshbhakt"})
        );
        assert_eq!(
            y("watch deshbhakt on youtube"),
            json!({"site": "youtube", "query": "deshbhakt", "play": true})
        );
        assert_eq!(youtube("play chess with me", false), None);
        assert_eq!(youtube("listen to me", false), None);
        assert_eq!(youtube("youtube is down again", false), None);
    }
}
