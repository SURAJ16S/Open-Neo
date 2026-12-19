//! Everyday requests understood by rules: lists, sums, conversions, alarms, spelling and
//! Windows' quick settings. A rule answers only when it understood every word of the request;
//! anything else goes on to the other rules and then the model.

use std::path::Path;

use neo_skills::builtin::{convert, schedule};
use serde_json::{Value, json};

use crate::intent::{Intent, clean, duration_minutes};

fn tool(name: &'static str, args: Value) -> Option<Intent> {
    Some(Intent::Tool { name, args })
}

/// `text` as typed, trimmed of its final punctuation, with `u` the same in lower case.
fn both(text: &str) -> (String, String) {
    let t = text.trim().trim_end_matches(['.', '!', '?']).trim();
    (t.to_string(), t.to_ascii_lowercase())
}

pub fn parse(text: &str) -> Option<Intent> {
    let (t, u) = both(text);
    lists(&t)
        .or_else(|| alarm(&u))
        .or_else(|| switches(&u))
        .or_else(|| spell(&u))
        .or_else(|| sum(&u))
        .or_else(|| conversion(&u))
}

// ------------------------------------------------------------------ lists

/// "my shopping list" → "shopping"; "my list" → ""; not a list → None.
fn list_of(s: &str) -> Option<String> {
    let s = s.trim().replace('-', " ");
    let mine = ["my ", "our "].iter().find_map(|p| s.strip_prefix(p));
    let the = s.strip_prefix("the ").unwrap_or(&s);
    let name = match mine.unwrap_or(the) {
        "list" => "",
        n => n.strip_suffix(" list")?,
    };
    let words = name.split_whitespace().count();
    // "the list" could be anything on the screen; "my list" is Neo's.
    if words > 3 || (words == 0 && mine.is_none()) || name.contains("list") {
        return None;
    }
    Some(name.to_string())
}

/// "milk, eggs and bread" → three items. To-do entries keep their "and" ("call mum and dad").
fn items(s: &str, list: &str) -> Vec<String> {
    let todo = neo_skills::builtin::lists::list_name(list) == "to-do";
    let mut all = vec![];
    for part in s.split([',', ';']) {
        let part = part.trim();
        let part = part.strip_prefix("and ").unwrap_or(part);
        match todo {
            true => all.push(part),
            false => all.extend(part.split(" and ")),
        }
    }
    all.into_iter()
        .map(str::trim)
        .map(|i| {
            ["some ", "a ", "an ", "to "]
                .iter()
                .find_map(|a| i.strip_prefix(a))
                .unwrap_or(i)
                .to_string()
        })
        .filter(|i| !i.is_empty())
        .collect()
}

pub fn lists(text: &str) -> Option<Intent> {
    let (t, u) = both(text);
    let change = |action: &str, what: &str, list: String| {
        tool(
            "list.change",
            json!({ "action": action, "list": list, "items": items(what, &list) }),
        )
    };
    // "what's on my shopping list", "read me my to-do list"
    for p in [
        "what's on ",
        "whats on ",
        "what is on ",
        "what's in ",
        "what is in ",
        "read me ",
        "read out ",
        "read ",
        "show me ",
        "show ",
        "tell me ",
        "check ",
    ] {
        if let Some(l) = u.strip_prefix(p).and_then(list_of) {
            return tool("list.show", json!({ "list": l }));
        }
    }
    if matches!(
        u.as_str(),
        "what lists do i have" | "show my lists" | "what are my lists" | "read my lists"
    ) {
        return tool("list.show", json!({}));
    }
    if matches!(u.as_str(), "what do i need to buy" | "what should i buy") {
        return tool("list.show", json!({ "list": "shopping" }));
    }
    for p in ["clear ", "empty ", "delete ", "wipe "] {
        if let Some(l) = u.strip_prefix(p).and_then(list_of) {
            return change("clear", "", l);
        }
    }
    // "mark pay rent as done", "mark pay rent done on my to-do list"
    if let Some(r) = u.strip_prefix("mark ") {
        let at = t.len() - r.len();
        let (r, list) = match r.rsplit_once(" on ").or_else(|| r.rsplit_once(" in ")) {
            Some((a, l)) => match list_of(l) {
                Some(l) => (a, l),
                None => (r, String::new()),
            },
            None => (r, String::new()),
        };
        let what = [" as done", " as complete", " as completed", " done", " off"]
            .iter()
            .find_map(|e| r.strip_suffix(e))?;
        return change("done", &t[at..at + what.len()], list);
    }
    const ADD: &[&str] = &[" to ", " on to ", " onto ", " on ", " in "];
    const OFF: &[&str] = &[" off ", " from ", " off of ", " on ", " out of "];
    const VERBS: &[(&str, &str, &[&str])] = &[
        ("add ", "add", ADD),
        ("put ", "add", ADD),
        ("write ", "add", &[" on ", " to ", " onto "]),
        ("note ", "add", &[" on ", " to "]),
        ("remove ", "remove", OFF),
        ("delete ", "remove", OFF),
        ("take ", "remove", OFF),
        ("cross ", "done", OFF),
        ("tick ", "done", OFF),
        ("check ", "done", OFF),
    ];
    for (verb, action, joins) in VERBS {
        let Some(r) = u.strip_prefix(verb) else {
            continue;
        };
        // "add to my shopping list milk and eggs"
        if *action == "add"
            && let Some(x) = r.strip_prefix("to ")
            && let Some(i) = x.find(" list")
            && let Some(list) = list_of(&x[..i + 5])
        {
            let what = t[t.len() - x.len() + i + 5..].trim_start_matches([':', ',', ' ']);
            return (!what.is_empty())
                .then(|| change("add", what, list))
                .flatten();
        }
        for j in *joins {
            let Some(i) = r.rfind(j) else { continue };
            let Some(list) = list_of(&r[i + j.len()..]) else {
                continue;
            };
            let mut what = r[..i].trim_end_matches(" off").trim();
            what = what.strip_prefix("off ").unwrap_or(what);
            // "add milk to my shopping list and eggs to my other list" is two requests.
            if what.is_empty() || what.contains(" list") {
                return None;
            }
            let at = r.find(what)? + t.len() - r.len();
            return change(action, t.get(at..at + what.len())?, list);
        }
    }
    None
}

// ------------------------------------------------------------------ alarms

/// "6", "6:30", "6.30", "6 30", "six thirty", "half past six", "quarter to seven" → "6:30".
fn clock(words: &[&str]) -> Option<String> {
    let n = |w: &str| crate::commands::number(w);
    let hm = |h: i64, m: i64| {
        ((0..24).contains(&h) && (0..60).contains(&m)).then(|| format!("{h}:{m:02}"))
    };
    match words {
        ["noon" | "midday"] => Some("noon".into()),
        ["midnight"] => Some("midnight".into()),
        ["half", "past", h] => hm(n(h)?, 30),
        ["quarter", "past", h] => hm(n(h)?, 15),
        ["quarter", "to", h] => match n(h)? {
            1 => hm(12, 45),
            h => hm(h - 1, 45),
        },
        [one] => match one.split_once([':', '.']) {
            Some((h, m)) if m.len() == 2 => hm(h.parse().ok()?, m.parse().ok()?),
            Some(_) => None,
            // "630", "1845"
            None if one.len() >= 3 && one.chars().all(|c| c.is_ascii_digit()) => {
                let (h, m) = one.split_at(one.len() - 2);
                hm(h.parse().ok()?, m.parse().ok()?)
            }
            None => hm(n(one)?, 0),
        },
        [h, "oclock" | "o'clock"] => hm(n(h)?, 0),
        [h, m @ ..] if m.len() <= 2 => hm(n(h)?, n(&m.join(" "))?),
        _ => None,
    }
}

/// "at 6:30 in the morning tomorrow" → the arguments of alarm.set. None if any word is left over.
fn alarm_time(s: &str, waking: bool) -> Option<Value> {
    if s.split_whitespace().next() == Some("in") && !s.starts_with("in the ") {
        let m = duration_minutes(s)?;
        let known = |w: &str| {
            w.parse::<f64>().is_ok()
                || crate::commands::number(w).is_some()
                || ["in", "a", "an", "half", "and"].contains(&w)
                || ["min", "hour", "hr", "sec"]
                    .iter()
                    .any(|x| w.starts_with(x))
        };
        // One length of time only: "an hour and ten minutes" goes to the model.
        let lengths = s
            .split_whitespace()
            .filter(|w| w.starts_with("min") || w.starts_with("hour"));
        return (s.split_whitespace().all(known) && lengths.count() <= 1)
            .then(|| json!({ "in_minutes": m }));
    }
    let s = s
        .replace("a.m", "am")
        .replace("p.m", "pm")
        .replace("am.", "am")
        .replace("pm.", "pm");
    let mut part = "";
    let (mut tomorrow, mut days, mut time) = (false, Vec::new(), Vec::new());
    let mut repeating = false;
    for w in s.split([' ', ',']).filter(|w| !w.is_empty()) {
        let day = schedule::parse_days(w).is_some();
        match w {
            "at" | "for" | "in" | "the" | "on" | "this" | "by" => {}
            "tomorrow" => tomorrow = true,
            "today" => {}
            "am" | "pm" => part = w,
            "every" | "each" | "daily" | "everyday" | "weekdays" | "weekends" => {
                repeating = true;
                days.push(w);
            }
            "morning" => part = "am",
            "afternoon" | "evening" | "night" | "tonight" => part = "pm",
            "and" if repeating => days.push(w),
            _ if day => days.push(w),
            _ => match (w.strip_suffix("am"), w.strip_suffix("pm")) {
                (Some(x), _) if !x.is_empty() => {
                    time.push(x);
                    part = "am";
                }
                (_, Some(x)) if !x.is_empty() => {
                    time.push(x);
                    part = "pm";
                }
                _ => time.push(w),
            },
        }
    }
    let at = clock(&time)?;
    // "on Friday" once is not something an alarm can do yet; the plural or "every" repeats.
    if !days.is_empty() && !repeating && !days.iter().all(|d| d.ends_with("days")) {
        return None;
    }
    let hour: u32 = at.split(':').next()?.parse().unwrap_or(0);
    let at = match part {
        _ if !at.contains(':') || hour > 12 || hour == 0 => at,
        // Waking up and "tomorrow at 7" mean the morning unless said otherwise.
        "" if waking || tomorrow || repeating => format!("{at} am"),
        "" => at,
        p => format!("{at} {p}"),
    };
    let mut a = json!({ "at": at });
    if tomorrow {
        a["tomorrow"] = json!(true);
    }
    if !days.is_empty() {
        // "every morning" lost its word to am.
        let d = match days.as_slice() {
            ["every" | "each"] => "every day".to_string(),
            d => d.join(" "),
        };
        schedule::parse_days(&d)?;
        a["repeat"] = json!(d);
    }
    Some(a)
}

fn alarm(u: &str) -> Option<Intent> {
    for p in ["wake me up ", "wake me "] {
        if let Some(r) = u.strip_prefix(p) {
            return tool("alarm.set", alarm_time(r, true)?);
        }
    }
    if !u.contains("alarm") {
        return None;
    }
    if matches!(
        u,
        "what alarms do i have"
            | "what alarms are set"
            | "list my alarms"
            | "show my alarms"
            | "do i have an alarm"
            | "do i have any alarms"
            | "do i have an alarm set"
            | "when is my alarm"
            | "when's my alarm"
            | "what time is my alarm"
            | "what time is my alarm set for"
            | "check my alarms"
    ) {
        return tool("schedule.list", json!({ "only": "alarm" }));
    }
    for p in [
        "cancel ",
        "delete ",
        "remove ",
        "turn off ",
        "switch off ",
        "stop ",
        "clear ",
    ] {
        let Some(r) = u.strip_prefix(p) else { continue };
        let all = r.contains("alarms");
        let rest: Vec<&str> = r
            .split_whitespace()
            .filter(|w| {
                !matches!(
                    *w,
                    "alarm" | "alarms" | "my" | "the" | "all" | "of" | "every"
                )
            })
            .collect();
        if rest.is_empty() {
            return tool(
                "alarm.cancel",
                if all { json!({"all": true}) } else { json!({}) },
            );
        }
        let at = alarm_time(&rest.join(" "), false)?["at"].clone();
        return tool("alarm.cancel", json!({ "at": at }));
    }
    let r = [
        "set an alarm ",
        "set the alarm ",
        "set my alarm ",
        "set alarm ",
        "set a new alarm ",
        "make an alarm ",
        "create an alarm ",
        "put an alarm ",
        "i need an alarm ",
        "alarm ",
    ]
    .iter()
    .find_map(|p| u.strip_prefix(p));
    if let Some(r) = r {
        let (when, label) = match r.split_once(" called ").or_else(|| r.split_once(" to ")) {
            // "quarter to seven" is a time, not a reason.
            Some((w, l)) if !w.ends_with("quarter") => (w, l),
            _ => (r, ""),
        };
        let mut a = alarm_time(when, false)?;
        if !label.is_empty() {
            a["label"] = json!(label);
        }
        return tool("alarm.set", a);
    }
    // "set a 6 am alarm"
    let r = u
        .strip_suffix(" alarm")?
        .strip_prefix("set ")?
        .trim_start_matches("an ")
        .trim_start_matches("a ");
    tool("alarm.set", alarm_time(r, false)?)
}

/// What an answer to a ringing alarm asks for: Some(None) = off, Some(Some(n)) = again in n minutes.
fn alarm_answer(heard: &str) -> Option<Option<f64>> {
    let t = clean(heard);
    let t = ["hello neo", "hi neo"]
        .iter()
        .find_map(|p| t.strip_prefix(p))
        .unwrap_or(&t)
        .trim_start_matches([',', '.', '!', ' ']);
    let words: Vec<&str> = t
        .split(|c: char| !c.is_alphanumeric() && c != '\'')
        .filter(|w| !w.is_empty())
        .collect();
    if words.is_empty() || words.len() > 8 {
        return None;
    }
    if t.contains("snooze") || t.contains("more minutes") || t.contains("more minute") {
        let n = words.iter().find_map(|w| crate::commands::number(w));
        return Some(Some(
            duration_minutes(t)
                .or(n.map(|n| n as f64))
                .unwrap_or(10.0)
                .clamp(1.0, 120.0),
        ));
    }
    let up = [
        "i'm up",
        "i am up",
        "i'm awake",
        "i am awake",
        "okay i'm up",
    ]
    .contains(&t);
    let off = words.len() <= 5
        && words.iter().any(|w| {
            matches!(
                *w,
                "stop" | "off" | "cancel" | "quiet" | "enough" | "dismiss" | "silence"
            )
        });
    (up || off || t.contains("shut up")).then_some(None)
}

/// Is an alarm ringing, and is this someone answering it?
pub fn answers_alarm(dir: &Path, heard: &str) -> bool {
    alarm_answer(heard).is_some() && schedule::ringing(dir).is_some()
}

/// The Stop button was pressed: end the ringing without a word.
pub fn silence_alarm(dir: &Path) {
    if let Err(e) = schedule::answer(dir, None) {
        tracing::warn!("alarm: {e}");
    }
}

/// Answer the ringing alarm, and what to say about it.
pub fn answer_alarm(dir: &Path, heard: &str) -> Option<String> {
    let snooze = alarm_answer(heard)?;
    schedule::ringing(dir)?;
    if let Err(e) = schedule::answer(dir, snooze) {
        tracing::warn!("alarm: {e}");
        return Some("Sorry, I couldn't change the alarm.".into());
    }
    Some(match snooze {
        Some(m) => {
            let s = if m == 1.0 { "" } else { "s" };
            format!("Okay, {} more minute{s}.", convert::nice(m).0)
        }
        None => "Okay, the alarm is off.".into(),
    })
}

// ------------------------------------------------------------------ Windows switches

fn switches(u: &str) -> Option<Intent> {
    let set = |what: &str, state: &str| tool("pc.switch", json!({ "what": what, "state": state }));
    if matches!(
        u,
        "empty the recycle bin"
            | "empty recycle bin"
            | "empty my recycle bin"
            | "empty the trash"
            | "empty the bin"
            | "clear the recycle bin"
            | "clear recycle bin"
            | "clean the recycle bin"
    ) {
        return tool("recycle.empty", json!({}));
    }
    if matches!(
        u,
        "what's using my memory"
            | "what is using my memory"
            | "what's using the memory"
            | "what's using my ram"
            | "what is using my ram"
            | "which app is using the most memory"
            | "what's using the most memory"
    ) {
        return tool("system.status", json!({ "about": "memory" }));
    }
    if matches!(
        u,
        "what's using my cpu" | "what is using my cpu" | "which app is using the most cpu"
    ) {
        return tool("system.status", json!({ "about": "cpu" }));
    }
    if matches!(
        u,
        "what sound devices do i have"
            | "what speakers do i have"
            | "which speaker is playing"
            | "list sound devices"
            | "list my speakers"
            | "where is the sound playing"
    ) {
        return tool("sound.output", json!({}));
    }
    for p in [
        "switch the sound to ",
        "switch sound to ",
        "switch the audio to ",
        "switch audio to ",
        "change the sound to ",
        "change the speaker to ",
        "change the audio output to ",
        "change sound output to ",
        "move the sound to ",
        "play sound through ",
        "play the sound through ",
        "play sound on ",
        "play the sound on ",
        "play audio through ",
    ] {
        if let Some(d) = u.strip_prefix(p) {
            return tool("sound.output", json!({ "device": d }));
        }
    }
    if matches!(
        u,
        "use my headphones"
            | "use the headphones"
            | "switch to my headphones"
            | "switch to headphones"
            | "switch to the headphones"
            | "switch to the speakers"
            | "switch to speakers"
            | "use the speakers"
            | "use the laptop speakers"
    ) {
        let d = u
            .trim_start_matches("switch to ")
            .trim_start_matches("use ");
        return tool("sound.output", json!({ "device": d }));
    }
    if ["mute ", "unmute "].iter().any(|v| u.starts_with(v)) {
        let what = u.split_once(' ')?.1;
        return matches!(
            what,
            "my microphone" | "the microphone" | "microphone" | "my mic" | "the mic" | "mic"
        )
        .then(|| set("microphone", if u.starts_with('m') { "off" } else { "on" }))
        .flatten();
    }
    const NAMES: &[(&str, &str)] = &[
        ("dark mode", "dark_mode"),
        ("dark theme", "dark_mode"),
        ("light mode", "light"),
        ("light theme", "light"),
        ("microphone", "microphone"),
        ("night light", "night_light"),
        ("nightlight", "night_light"),
        ("night mode", "night_light"),
        ("do not disturb", "do_not_disturb"),
        ("don't disturb", "do_not_disturb"),
        ("battery saver", "energy_saver"),
        ("energy saver", "energy_saver"),
        ("power saver", "energy_saver"),
        ("battery saving mode", "energy_saver"),
    ];
    let (name, what) = NAMES.iter().find(|n| u.contains(n.0))?;
    let (mut on, mut off) = (false, false);
    for w in u.replace(name, "").split_whitespace() {
        match w {
            "on" | "enable" | "activate" | "start" | "use" => on = true,
            "off" | "disable" | "deactivate" | "stop" => off = true,
            "turn" | "switch" | "the" | "my" | "put" | "set" | "pc" | "to" | "mode" | "windows"
            | "change" | "go" | "into" | "in" | "it" | "computer" => {}
            _ => return None,
        }
    }
    // "switch to dark mode" names no state: on. "dark mode" alone could be a question.
    if !on && !off {
        on = u.contains(" to ") || u.starts_with("go ");
    }
    match (on, off) {
        (true, false) if *what == "light" => set("dark_mode", "off"),
        (false, true) if *what == "light" => set("dark_mode", "on"),
        (true, false) => set(what, "on"),
        (false, true) => set(what, "off"),
        _ => None,
    }
}

fn spell(u: &str) -> Option<Intent> {
    let w = [
        "how do you spell ",
        "how do i spell ",
        "how to spell ",
        "how is ",
        "spell the word ",
        "spell ",
    ]
    .iter()
    .find_map(|p| {
        let r = u.strip_prefix(p)?;
        match *p {
            "how is " => r.strip_suffix(" spelled").or(r.strip_suffix(" spelt")),
            _ => Some(r),
        }
    })?;
    let one = w.split_whitespace().count() == 1 && !matches!(w, "it" | "that" | "this" | "check");
    one.then(|| tool("words.spell", json!({ "word": w })))
        .flatten()
}

// ------------------------------------------------------------------ sums

/// Reads numbers, as digits or words, off the front of a sentence.
struct Words<'a> {
    w: Vec<&'a str>,
    i: usize,
}

impl<'a> Words<'a> {
    fn peek(&self) -> &'a str {
        self.w.get(self.i).copied().unwrap_or("")
    }
    fn done(&self) -> bool {
        self.i >= self.w.len()
    }
    /// Step past these words if they come next.
    fn eat(&mut self, words: &str) -> bool {
        let want: Vec<&str> = words.split(' ').collect();
        let hit = self.w[self.i.min(self.w.len())..].starts_with(&want);
        if hit {
            self.i += want.len();
        }
        hit
    }
    /// "2,400", "two hundred and fifty", "1.5 million", "three point five", "two lakh".
    fn number(&mut self) -> Option<f64> {
        let start = self.i;
        let (mut total, mut part, mut any) = (0.0, 0.0, false);
        let mut negative = false;
        if matches!(self.peek(), "minus" | "negative") {
            (negative, self.i) = (true, self.i + 1);
        }
        loop {
            let w = self.peek();
            let digits = w.replace(',', "");
            if let Some(v) = digits
                .parse::<f64>()
                .ok()
                .filter(|_| w.starts_with(|c: char| c.is_ascii_digit() || c == '.' || c == '-'))
            {
                // Two numbers side by side are not one number.
                if any {
                    break;
                }
                part = v;
            } else if let Some(v) = crate::commands::number(w).filter(|_| !w.is_empty()) {
                // "twenty five" and "hundred five" go on; "five six" doesn't.
                let v = v as f64;
                let room = part % 100.0;
                let fits = !any || room == 0.0 || (room >= 20.0 && room % 10.0 == 0.0 && v < 10.0);
                if !fits || (any && part == 0.0 && total == 0.0) {
                    break;
                }
                part += v;
            } else if w == "hundred" && any {
                part *= 100.0;
            } else if let Some(m) = match w {
                "thousand" => Some(1e3),
                "lakh" | "lakhs" | "lac" => Some(1e5),
                "million" => Some(1e6),
                "crore" | "crores" => Some(1e7),
                "billion" => Some(1e9),
                _ => None,
            }
            .filter(|_| any)
            {
                total += part * m;
                part = 0.0;
            } else if w == "point" && any {
                self.i += 1;
                let mut frac = String::new();
                while let Some(d) = match self.peek().parse::<u32>() {
                    Ok(d) => Some(d as i64),
                    Err(_) => crate::commands::number(self.peek()).filter(|d| *d < 10),
                } {
                    frac += &d.to_string();
                    self.i += 1;
                }
                let f: f64 = format!("0.{frac}").parse().ok()?;
                part += f;
                // "one point five million"
                continue;
            } else if w == "and"
                && any
                && self.w[..self.i]
                    .last()
                    .is_some_and(|p| matches!(*p, "hundred" | "thousand" | "lakh" | "million"))
            {
                let next = self.w.get(self.i + 1).copied().unwrap_or("");
                if crate::commands::number(next).is_none() {
                    break;
                }
                self.i += 1;
                continue;
            } else {
                break;
            }
            any = true;
            self.i += 1;
        }
        if !any {
            self.i = start;
            return None;
        }
        let v = total + part;
        Some(if negative { -v } else { v })
    }
}

/// Without "what's", "how much is", "calculate" and the like; None if nothing was asked.
fn question(u: &str) -> &str {
    let u = [
        "what's ",
        "whats ",
        "what is ",
        "how much is ",
        "calculate ",
        "compute ",
        "work out ",
        "tell me ",
    ]
    .iter()
    .find_map(|p| u.strip_prefix(p))
    .unwrap_or(u);
    [" equal to", " equals", " equal", " ="]
        .iter()
        .find_map(|s| u.strip_suffix(s))
        .unwrap_or(u)
        .trim()
}

/// Signs as words, each on its own.
fn spaced(u: &str) -> String {
    let mut s = u.to_string();
    for (sign, word) in [
        ("×", " times "),
        ("*", " times "),
        ("÷", " divided by "),
        ("/", " divided by "),
        ("+", " plus "),
        ("^", " to the power of "),
        (" - ", " minus "),
        (" x ", " times "),
        ("%", " percent "),
        ("per cent", "percent"),
        ("₹", " "),
        ("$", " "),
        ("€", " "),
        ("£", " "),
        ("-", " "),
    ] {
        // A minus right before a digit belongs to the number; other hyphens join words.
        if sign == "-" {
            let c: Vec<char> = s.chars().collect();
            s = (0..c.len())
                .map(|i| {
                    let negative = c.get(i + 1).is_some_and(|d| d.is_ascii_digit())
                        && (i == 0 || c[i - 1] == ' ');
                    if c[i] == '-' && !negative { ' ' } else { c[i] }
                })
                .collect();
        } else {
            s = s.replace(sign, word);
        }
    }
    s
}

fn sum(u: &str) -> Option<Intent> {
    let s = spaced(question(u));
    let mut w = Words {
        w: s.split_whitespace().collect(),
        i: 0,
    };
    let n = |v: f64| convert::nice(v).0;
    // Very small or long numbers keep every digit in the sum itself.
    let x = |v: f64| format!("({v})");
    let answer =
        |expr: String, said: String| tool("calc.eval", json!({ "expression": expr, "said": said }));
    // "add 5 and 7", "divide 100 by 4", "split 1200 between 4 people"
    for (verb, joins, sign, word) in [
        ("add", &["and", "to", "plus"][..], '+', "plus"),
        ("subtract", &["from"], '-', "minus"),
        ("multiply", &["by", "and", "with"], '*', "times"),
        ("divide", &["by"], '/', "divided by"),
        (
            "split",
            &["between", "among", "by", "into"],
            '/',
            "divided by",
        ),
    ] {
        if !w.eat(verb) {
            continue;
        }
        let a = w.number()?;
        if !joins.iter().any(|j| w.eat(j)) {
            return None;
        }
        let b = w.number()?;
        if verb == "split" {
            let _ = w.eat("people") || w.eat("of us") || w.eat("ways") || w.eat("friends");
        }
        let (a, b) = if verb == "subtract" { (b, a) } else { (a, b) };
        return w
            .done()
            .then(|| {
                answer(
                    format!("{} {sign} {}", x(a), x(b)),
                    format!("{} {word} {}", n(a), n(b)),
                )
            })
            .flatten();
    }
    for (p, power, name) in [
        ("square root of", "0.5", "The square root of"),
        ("cube root of", "(1/3)", "The cube root of"),
    ] {
        let _ = w.eat("the");
        if w.eat(p) {
            let v = w.number()?;
            return w
                .done()
                .then(|| answer(format!("{}^{power}", x(v)), format!("{name} {}", n(v))))
                .flatten();
        }
    }
    for (p, by) in [
        ("half of", 2),
        ("a third of", 3),
        ("a quarter of", 4),
        ("quarter of", 4),
    ] {
        if w.eat(p) {
            let v = w.number()?;
            return w
                .done()
                .then(|| answer(format!("{}/{by}", x(v)), format!("{p} {}", n(v))))
                .flatten();
        }
    }
    let first = w.number()?;
    if w.eat("percent") {
        let (kind, expr): (&str, fn(f64, f64) -> String) = if w.eat("of") {
            ("of", |p, v| format!("({p})/100*({v})"))
        } else if w.eat("off") {
            ("off", |p, v| format!("({v})*(1-({p})/100)"))
        } else if w.eat("tip on") {
            ("tip on", |p, v| format!("({p})/100*({v})"))
        } else {
            return None;
        };
        let v = w.number()?;
        return w
            .done()
            .then(|| {
                answer(
                    expr(first, v),
                    format!("{} percent {kind} {}", n(first), n(v)),
                )
            })
            .flatten();
    }
    let (mut expr, mut said, mut ops) = (x(first), n(first), 0);
    while !w.done() {
        if w.eat("squared") || w.eat("square") {
            expr += "^2";
            said += " squared";
            ops += 1;
            continue;
        }
        if w.eat("cubed") || w.eat("cube") {
            expr += "^3";
            said += " cubed";
            ops += 1;
            continue;
        }
        let (sign, word) = [
            ("plus", '+', "plus"),
            ("add", '+', "plus"),
            ("minus", '-', "minus"),
            ("less", '-', "minus"),
            ("times", '*', "times"),
            ("multiplied by", '*', "times"),
            ("into", '*', "times"),
            ("divided by", '/', "divided by"),
            ("over", '/', "divided by"),
            ("to the power of", '^', "to the power of"),
            ("to the power", '^', "to the power of"),
        ]
        .iter()
        .find(|o| w.eat(o.0))
        .map(|o| (o.1, o.2))?;
        let v = w.number()?;
        expr += &format!(" {sign} {}", x(v));
        said += &format!(" {word} {}", n(v));
        ops += 1;
    }
    (ops > 0).then(|| answer(expr, said)).flatten()
}

// ------------------------------------------------------------------ conversions

enum Measure {
    Unit(&'static convert::Unit),
    Money(&'static str),
}

/// What a name can mean: "pounds" is a weight and money.
fn measures(name: &str) -> Vec<Measure> {
    let mut all = vec![];
    if let Some(u) = convert::unit(name) {
        all.push(Measure::Unit(u));
    }
    if let Some(c) = convert::currency(name) {
        all.push(Measure::Money(c));
    }
    all
}

/// The two names read as the same kind of thing, as a tool call.
fn pair(value: f64, from: &str, to: &str) -> Option<Intent> {
    for f in measures(from) {
        for t in measures(to) {
            match (&f, &t) {
                (Measure::Unit(a), Measure::Unit(b)) if a.0 == b.0 => {
                    return tool(
                        "convert.units",
                        json!({ "value": value, "from": a.3, "to": b.3 }),
                    );
                }
                (Measure::Money(a), Measure::Money(b)) => {
                    return tool(
                        "convert.currency",
                        json!({ "amount": value, "from": a, "to": b }),
                    );
                }
                _ => {}
            }
        }
    }
    None
}

/// "5 miles", "a mile", "5 feet 6 inches" (in feet), "$100" → amount and unit.
fn quantity(s: &str) -> Option<(f64, String)> {
    let mut s = s.trim().to_string();
    for sign in ["$", "₹", "€", "£"] {
        if let Some(r) = s.strip_prefix(sign) {
            s = format!("{} {sign}", r.trim());
        }
    }
    // "5km" → "5 km"
    let c: Vec<char> = s.chars().collect();
    let mut spaced = String::new();
    for (i, ch) in c.iter().enumerate() {
        if i > 0 && c[i - 1].is_ascii_digit() && (ch.is_alphabetic() || *ch == '°') {
            spaced.push(' ');
        }
        spaced.push(*ch);
    }
    let mut w = Words {
        w: spaced.split_whitespace().collect(),
        i: 0,
    };
    let value = match w.peek() {
        "a" | "an" | "the" => {
            w.i += 1;
            1.0
        }
        _ => w.number().unwrap_or(1.0),
    };
    let rest = &w.w[w.i..];
    for n in (1..=rest.len().min(3)).rev() {
        let name = rest[..n].join(" ");
        if measures(&name).is_empty() {
            continue;
        }
        if n == rest.len() {
            return Some((value, name));
        }
        // "5 feet 6 inches"
        let (more, small) = quantity(&rest[n..].join(" "))?;
        let (a, b) = (convert::unit(&name)?, convert::unit(&small)?);
        return Some((value + convert::convert(more, b, a)?, name));
    }
    None
}

fn conversion(u: &str) -> Option<Intent> {
    // "how many kilometres are in 5 miles"
    if let Some(r) = u
        .strip_prefix("how many ")
        .or_else(|| u.strip_prefix("how much "))
    {
        for j in [
            " are there in ",
            " are in ",
            " is in ",
            " in ",
            " is ",
            " are ",
        ] {
            if let Some((to, q)) = r.split_once(j)
                && let Some((v, from)) = quantity(q)
                && let Some(i) = pair(v, &from, to)
            {
                return Some(i);
            }
        }
    }
    let r = u
        .strip_prefix("convert ")
        .or_else(|| u.strip_prefix("change "))
        .unwrap_or(question(u));
    let r = r
        .strip_suffix(" exchange rate")
        .or_else(|| r.strip_suffix(" rate"))
        .unwrap_or(r);
    for j in [" into ", " to ", " in "] {
        if let Some((q, to)) = r.rsplit_once(j)
            && let Some((v, from)) = quantity(q)
            && let Some(i) = pair(v, &from, to.trim())
        {
            return Some(i);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(said: &str) -> (&'static str, Value) {
        match crate::intent::parse(said) {
            Some(Intent::Tool { name, args }) => (name, args),
            other => panic!("{said}: {other:?}"),
        }
    }

    #[test]
    fn lists_by_voice() {
        for (said, action, list, what) in [
            (
                "Add milk, eggs and bread to my shopping list.",
                "add",
                "shopping",
                &["milk", "eggs", "bread"][..],
            ),
            (
                "Put call Sam and Priya on my to-do list",
                "add",
                "to do",
                &["call Sam and Priya"],
            ),
            (
                "add to my grocery list some rice",
                "add",
                "grocery",
                &["rice"],
            ),
            ("add AA batteries to my list", "add", "", &["AA batteries"]),
            (
                "take milk off my shopping list",
                "remove",
                "shopping",
                &["milk"],
            ),
            (
                "cross off eggs from the shopping list",
                "done",
                "shopping",
                &["eggs"],
            ),
            ("mark Pay Rent as done", "done", "", &["Pay Rent"]),
            ("clear my shopping list", "clear", "shopping", &[]),
            (
                "add socks to the packing list",
                "add",
                "packing",
                &["socks"],
            ),
        ] {
            let want = json!({"action": action, "list": list, "items": what});
            assert_eq!(args(said), ("list.change", want), "{said}");
        }
        for (said, list) in [
            ("What's on my to-do list?", "to do"),
            ("hey neo read my shopping list", "shopping"),
            ("what do I need to buy", "shopping"),
        ] {
            assert_eq!(args(said), ("list.show", json!({ "list": list })), "{said}");
        }
        // Not about a list of Neo's.
        for said in [
            "add a bullet list with milk eggs and bread",
            "delete milk",
            "take a screenshot",
            "put this window on the left",
        ] {
            assert_eq!(lists(said), None, "{said}");
        }
        let two =
            crate::intent::parse("add milk to my shopping list and add call Sam to my to-do list");
        assert!(matches!(two, Some(Intent::Steps(s)) if s.len() == 2));
    }

    #[test]
    fn sums_by_voice() {
        for (said, expr, spoken) in [
            (
                "what's 18 percent of 2400",
                "(18)/100*(2400)",
                "18 percent of 2400",
            ),
            (
                "What is 25% off 1,200?",
                "(1200)*(1-(25)/100)",
                "25 percent off 1200",
            ),
            ("twelve times thirty seven", "(12) * (37)", "12 times 37"),
            ("calculate 5 + 3 * 2", "(5) + (3) * (2)", "5 plus 3 times 2"),
            ("7 x 8", "(7) * (8)", "7 times 8"),
            (
                "two hundred and fifty minus seventy five",
                "(250) - (75)",
                "250 minus 75",
            ),
            (
                "what's 2 lakh divided by 12",
                "(200000) / (12)",
                "200000 divided by 12",
            ),
            ("three point five plus one", "(3.5) + (1)", "3.5 plus 1"),
            ("square root of 144", "(144)^0.5", "The square root of 144"),
            (
                "split 1200 between 4 people",
                "(1200) / (4)",
                "1200 divided by 4",
            ),
            ("subtract 5 from twenty", "(20) - (5)", "20 minus 5"),
            ("9 squared", "(9)^2", "9 squared"),
            ("how much is 10 - 4", "(10) - (4)", "10 minus 4"),
        ] {
            assert_eq!(
                args(said),
                ("calc.eval", json!({"expression": expr, "said": spoken})),
                "{said}"
            );
            neo_skills::builtin::basic::eval(expr).unwrap();
        }
        for said in [
            "5",
            "what is love",
            "five six plus",
            "type 5 plus 3",
            "12 percent",
            "add a comma after hello",
            "split the bill",
        ] {
            assert_eq!(sum(&said.to_lowercase()), None, "{said}");
        }
    }

    #[test]
    fn conversions_by_voice() {
        for (said, v, from, to) in [
            ("convert 5 miles to km", 5.0, "miles", "kilometres"),
            (
                "How many centimetres are in 5 feet 6 inches?",
                5.5,
                "feet",
                "centimetres",
            ),
            (
                "what's 100 fahrenheit in celsius",
                100.0,
                "degrees Fahrenheit",
                "degrees Celsius",
            ),
            ("how many cups in a litre", 1.0, "litres", "cups"),
            ("150 pounds in kilos", 150.0, "pounds", "kilograms"),
            ("10km in miles", 10.0, "kilometres", "miles"),
            ("how many days in 3 weeks", 3.0, "weeks", "days"),
        ] {
            let want = json!({"value": v, "from": from, "to": to});
            assert_eq!(args(said), ("convert.units", want), "{said}");
        }
        for (said, v, from, to) in [
            ("convert 100 dollars to rupees", 100.0, "USD", "INR"),
            ("how much is $50 in rupees", 50.0, "USD", "INR"),
            ("what's 20 pounds in euros", 20.0, "GBP", "EUR"),
            ("dollar to rupee rate", 1.0, "USD", "INR"),
            (
                "convert two lakh rupees into US dollars",
                200000.0,
                "INR",
                "USD",
            ),
        ] {
            let want = json!({"amount": v, "from": from, "to": to});
            assert_eq!(args(said), ("convert.currency", want), "{said}");
        }
        for said in [
            "how many days in february",
            "convert this to pdf",
            "what's the weather in pune",
            "go to settings",
        ] {
            assert_eq!(conversion(said), None, "{said}");
        }
    }

    #[test]
    fn alarms_by_voice() {
        for (said, want) in [
            ("set an alarm for 6 am", json!({"at": "6:00 am"})),
            ("Wake me up at 6:30.", json!({"at": "6:30 am"})),
            (
                "wake me up at seven tomorrow",
                json!({"at": "7:00 am", "tomorrow": true}),
            ),
            ("set an alarm for 7", json!({"at": "7:00"})),
            ("set alarm at 6.30 p.m.", json!({"at": "6:30 pm"})),
            (
                "set an alarm for half past six in the evening",
                json!({"at": "6:30 pm"}),
            ),
            ("set an alarm for quarter to seven", json!({"at": "6:45"})),
            (
                "set an alarm for 6 every morning",
                json!({"at": "6:00 am", "repeat": "every day"}),
            ),
            (
                "set an alarm for 6:30 am every weekday",
                json!({"at": "6:30 am", "repeat": "every weekday"}),
            ),
            (
                "set an alarm every monday and friday at 5 pm",
                json!({"at": "5:00 pm", "repeat": "every monday and friday"}),
            ),
            ("wake me up in 20 minutes", json!({"in_minutes": 20.0})),
            (
                "set an alarm for 5 pm called gym",
                json!({"at": "5:00 pm", "label": "gym"}),
            ),
            ("set a 6 am alarm", json!({"at": "6:00 am"})),
            ("set an alarm for 1845", json!({"at": "18:45"})),
        ] {
            assert_eq!(args(said), ("alarm.set", want), "{said}");
        }
        assert_eq!(
            args("cancel my 6 am alarm"),
            ("alarm.cancel", json!({"at": "6:00 am"}))
        );
        assert_eq!(
            args("delete all alarms"),
            ("alarm.cancel", json!({"all": true}))
        );
        assert_eq!(args("turn off my alarm"), ("alarm.cancel", json!({})));
        assert_eq!(args("what alarms do I have").0, "schedule.list");
        // Not understood in full: the model's turn.
        for said in [
            "set an alarm for my birthday",
            "wake me up before the match",
            "set an alarm for friday at 6",
            "what is an alarm",
        ] {
            assert_eq!(alarm(said), None, "{said}");
        }
    }

    #[test]
    fn a_ringing_alarm_is_answered() {
        for said in [
            "Stop.",
            "stop the alarm",
            "I'm up",
            "turn it off",
            "Hello Neo, stop",
            "okay, enough",
        ] {
            assert_eq!(alarm_answer(said), Some(None), "{said}");
        }
        assert_eq!(alarm_answer("snooze"), Some(Some(10.0)));
        assert_eq!(alarm_answer("snooze for 5 minutes"), Some(Some(5.0)));
        assert_eq!(alarm_answer("five more minutes"), Some(Some(5.0)));
        // What Neo itself says when it rings must never count.
        for said in ["Good morning. It's 6:30 AM. Gym.", "what's the weather", ""] {
            assert_eq!(alarm_answer(said), None, "{said}");
        }
        let d = tempfile::tempdir().unwrap();
        assert_eq!(answer_alarm(d.path(), "stop"), None, "nothing is ringing");
    }

    #[test]
    fn switches_by_voice() {
        for (said, what, state) in [
            ("turn on dark mode", "dark_mode", "on"),
            ("switch to light mode", "dark_mode", "off"),
            ("turn dark mode off", "dark_mode", "off"),
            ("mute my microphone", "microphone", "off"),
            ("unmute the mic", "microphone", "on"),
            ("turn on night light", "night_light", "on"),
            ("enable do not disturb", "do_not_disturb", "on"),
            ("turn off battery saver", "energy_saver", "off"),
        ] {
            let want = json!({"what": what, "state": state});
            assert_eq!(args(said), ("pc.switch", want), "{said}");
        }
        assert_eq!(args("mute").0, "volume.set");
        assert_eq!(
            args("use my headphones"),
            ("sound.output", json!({"device": "my headphones"}))
        );
        assert_eq!(args("empty the recycle bin").0, "recycle.empty");
        assert_eq!(
            args("what's using my memory"),
            ("system.status", json!({"about": "memory"}))
        );
        assert_eq!(
            args("how do you spell necessary?"),
            ("words.spell", json!({"word": "necessary"}))
        );
        for said in [
            "what is dark mode",
            "dark mode",
            "why is night light on",
            "spell check this document",
        ] {
            assert_eq!(parse(said), None, "{said}");
        }
    }
}
