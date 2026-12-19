//! Routines: a name ("good night") and a list of plain commands ("pause the music", "lock the
//! pc") run in order when the name is said, or by themselves at a time of day.
//!
//! A step is a sentence the rules in [`crate::intent`] understand without the model, so a routine
//! does exactly what its list says, and every step passes the same permission checks as a spoken
//! command. One failed step doesn't stop the rest. Saved in `<data_dir>/routines.json`.

use std::path::Path;

use chrono::{DateTime, Datelike, Duration, Local, NaiveTime};
use neo_skills::builtin::schedule::{days_text, parse_clock, parse_days};
use neo_skills::store::JsonStore;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::intent::{Intent, clean, parse};

/// Marks a routine started by its schedule or the Run button, not by speech.
pub const MARK: &str = "[routine] ";

/// A scheduled routine runs up to this long after its time. Later (the PC was off or asleep) it
/// is skipped: last night's "good night" must not lock the PC in the morning.
const GRACE_MIN: i64 = 5;

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Routine {
    pub name: String,
    pub steps: Vec<String>,
    /// Days it runs by itself (1 = Monday ... 7 = Sunday); empty = only when asked.
    #[serde(default)]
    pub days: Vec<u8>,
    /// Time of day for `days`, "22:30".
    #[serde(default)]
    pub at: String,
    /// The last date the schedule was dealt with, so it runs once a day.
    #[serde(default)]
    pub last_run: String,
}

impl Routine {
    fn time(&self) -> Option<NaiveTime> {
        NaiveTime::parse_from_str(&self.at, "%H:%M").ok()
    }

    /// "every weekday at 7:00 AM", or empty.
    pub fn when(&self) -> String {
        match self.time() {
            Some(t) if !self.days.is_empty() => {
                format!("{} at {}", days_text(&self.days), t.format("%-I:%M %p"))
            }
            _ => String::new(),
        }
    }
}

fn store(dir: &Path) -> JsonStore<Vec<Routine>> {
    JsonStore::new(dir, "routines.json")
}

/// What a new install starts with; the user can change or delete them.
fn starters() -> Vec<Routine> {
    let r = |name: &str, steps: &[&str]| Routine {
        name: name.into(),
        steps: steps.iter().map(|s| s.to_string()).collect(),
        ..Routine::default()
    };
    vec![
        r(
            "good night",
            &[
                "say Good night.",
                "pause the music",
                "set the brightness to 20 percent",
                "lock the pc",
            ],
        ),
        r(
            "good morning",
            &[
                "say Good morning.",
                "set the brightness to 70 percent",
                "what time is it",
                "what's the weather",
            ],
        ),
    ]
}

pub fn load(dir: &Path) -> Result<Vec<Routine>, String> {
    if !dir.join("routines.json").exists() {
        return Ok(starters());
    }
    store(dir).load().map_err(|e| e.to_string())
}

fn save(dir: &Path, all: Vec<Routine>) -> Result<(), String> {
    store(dir).save(&all).map_err(|e| e.to_string())
}

/// What one step does.
#[derive(Debug, PartialEq)]
pub enum Do {
    Say(String),
    Run(Vec<(&'static str, Value)>),
}

pub fn step(text: &str) -> Option<Do> {
    let t = text.trim();
    if t.get(..4).is_some_and(|p| p.eq_ignore_ascii_case("say ")) {
        let words = t[4..].trim();
        return (!words.is_empty()).then(|| Do::Say(words.to_string()));
    }
    match parse(t)? {
        Intent::Tool { name, args } => Some(Do::Run(vec![(name, args)])),
        Intent::Steps(s) => Some(Do::Run(s)),
        Intent::Cancel | Intent::Undo => None,
    }
}

/// Lowercase words only, so "Good night, Neo!" and "good night" compare equal.
fn plain(s: &str) -> String {
    let s: String = clean(s)
        .chars()
        .map(|c| match c {
            '\'' => c,
            c if c.is_alphanumeric() => c,
            _ => ' ',
        })
        .collect();
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    s.strip_suffix(" neo").unwrap_or(&s).to_string()
}

fn check(r: &mut Routine) -> Result<(), String> {
    r.name = plain(&r.name);
    if r.name.is_empty() || r.name.len() > 40 {
        return Err("a routine needs a short name, like “good night”".into());
    }
    if parse(&r.name).is_some() {
        return Err(format!(
            "“{}” is already a command, so pick another name",
            r.name
        ));
    }
    r.steps = r
        .steps
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if r.steps.is_empty() || r.steps.len() > 12 {
        return Err("a routine needs 1 to 12 steps".into());
    }
    if let Some(bad) = r.steps.iter().find(|s| s.len() > 200 || step(s).is_none()) {
        return Err(format!(
            "I don't understand the step “{bad}”. Use a short command, like “pause the music”"
        ));
    }
    r.days.sort_unstable();
    r.days.dedup();
    if r.days.iter().any(|d| !(1..=7).contains(d)) {
        return Err("unknown day".into());
    }
    if r.days.is_empty() {
        r.at.clear();
    } else if r.time().is_none() {
        return Err("pick a time of day for the schedule".into());
    }
    Ok(())
}

/// Add a routine, or replace the one called `original`. `now` keeps a time that has already
/// passed today from running at once.
pub fn put(
    dir: &Path,
    original: Option<&str>,
    mut r: Routine,
    now: DateTime<Local>,
) -> Result<Routine, String> {
    check(&mut r)?;
    let mut all = load(dir)?;
    let at = original.and_then(|o| all.iter().position(|x| x.name == o));
    let taken = |(i, x): (usize, &Routine)| x.name == r.name && Some(i) != at;
    if all.iter().enumerate().any(taken) {
        return Err(format!("there is already a routine called “{}”", r.name));
    }
    r.last_run = match r.time() {
        Some(t) if t <= now.time() => day(now),
        _ => String::new(),
    };
    match at {
        Some(i) => all[i] = r.clone(),
        None if all.len() >= 30 => return Err("30 routines is the most I can keep".into()),
        None => all.push(r.clone()),
    }
    save(dir, all)?;
    Ok(r)
}

pub fn delete(dir: &Path, name: &str) -> Result<(), String> {
    let mut all = load(dir)?;
    all.retain(|r| r.name != name);
    save(dir, all)
}

fn day(t: DateTime<Local>) -> String {
    t.format("%Y-%m-%d").to_string()
}

/// Names of the routines whose time has come, marked as run.
pub fn take_due(dir: &Path, now: DateTime<Local>) -> Result<Vec<String>, String> {
    let mut all = load(dir)?;
    let today = now.date_naive().weekday().number_from_monday() as u8;
    let mut due = Vec::new();
    for r in &mut all {
        let Some(t) = r.time().filter(|_| r.days.contains(&today)) else {
            continue;
        };
        let late = now.time() - t;
        if late >= Duration::zero() && late < Duration::minutes(GRACE_MIN) && r.last_run != day(now)
        {
            r.last_run = day(now);
            due.push(r.name.clone());
        }
    }
    if !due.is_empty() {
        save(dir, all)?; // before running, so nothing a routine does can make it run twice
    }
    Ok(due)
}

/// Something said about routines.
#[derive(Debug, PartialEq)]
pub enum Ask {
    Run(Routine),
    List,
    Create {
        name: String,
        steps: Vec<String>,
    },
    /// Creating failed on this part.
    Unclear(String),
    Schedule {
        name: String,
        days: Vec<u8>,
        at: String,
    },
    Unschedule(String),
}

pub fn ask(text: &str, all: &[Routine]) -> Option<Ask> {
    let find = |n: &str| {
        let n = n.trim();
        let n = n.strip_prefix("the ").unwrap_or(n);
        let n = n.strip_prefix("my ").unwrap_or(n);
        let n = n.strip_suffix(" routine").unwrap_or(n);
        all.iter().find(|r| r.name == n)
    };
    if let Some(n) = text.strip_prefix(MARK) {
        return all.iter().find(|r| r.name == n).cloned().map(Ask::Run);
    }
    let u = plain(text);
    if let Some(r) = find(&u) {
        return Some(Ask::Run(r.clone()));
    }
    if matches!(
        u.as_str(),
        "what routines do i have"
            | "what are my routines"
            | "list my routines"
            | "list routines"
            | "show my routines"
            | "which routines do i have"
    ) {
        return Some(Ask::List);
    }
    for p in ["stop running ", "don't run ", "do not run ", "unschedule "] {
        if let Some(rest) = u.strip_prefix(p) {
            let rest = rest
                .trim_end_matches(" automatically")
                .trim_end_matches(" by itself")
                .trim_end_matches(" every day");
            if let Some(r) = find(rest) {
                return Some(Ask::Unschedule(r.name.clone()));
            }
        }
    }
    for p in ["run ", "start ", "do ", "begin ", "schedule "] {
        let Some(rest) = u.strip_prefix(p) else {
            continue;
        };
        if let Some(r) = find(rest) {
            return Some(Ask::Run(r.clone()));
        }
        // "run good night every weekday at 10:30 pm" (from the cleaned text, which keeps the colon)
        let said = clean(text);
        let Some(i) = [" every ", " daily ", " on "]
            .iter()
            .find_map(|w| said.find(w))
        else {
            continue;
        };
        let name = plain(&said[..i]);
        if let Some(r) = name.strip_prefix(p).and_then(find)
            && let Some((days, at)) = parse_when(&said[i..])
        {
            return Some(Ask::Schedule {
                name: r.name.clone(),
                days,
                at,
            });
        }
    }
    create(text)
}

/// Whether `text` is exactly the name of a routine.
pub fn is_name(dir: &Path, text: &str) -> bool {
    load(dir).is_ok_and(|all| matches!(ask(text, &all), Some(Ask::Run(_))))
}

/// "every weekday at 7 am" → ([1,2,3,4,5], "07:00"). "every night at 11" means 11 PM.
fn parse_when(s: &str) -> Option<(Vec<u8>, String)> {
    let (day, clock) = s.trim().split_once(" at ")?;
    let days = parse_days(day)?;
    let mut clock = clock.trim().to_string();
    if !clock.contains(':') && !clock.contains('m') && clock != "noon" {
        clock += if day.contains("night") || day.contains("evening") {
            " pm"
        } else if day.contains("morning") {
            " am"
        } else {
            return None; // "at 7": morning or evening? Let the user say.
        };
    }
    let t = parse_clock(&clock, Local::now())?;
    Some((days, t.format("%H:%M").to_string()))
}

/// "When I say movie time, dim the screen and pause the music", "create a routine called movie
/// time that dims the screen".
fn create(text: &str) -> Option<Ask> {
    let t = text.trim().trim_end_matches(['.', '!']);
    let low = t.to_ascii_lowercase(); // same byte positions as `t`
    let (at, explicit) = [
        ("when i say ", false),
        ("whenever i say ", false),
        ("routine called ", true),
        ("routine named ", true),
    ]
    .iter()
    .find_map(|(p, explicit)| {
        let i = low.find(p)?;
        let lead = plain(&low[..i]);
        let ok = if *explicit {
            lead.split(' ')
                .any(|w| matches!(w, "create" | "make" | "add" | "new" | "save"))
        } else {
            matches!(lead.as_str(), "" | "so")
        };
        ok.then(|| (i + p.len(), *explicit))
    })?;
    let rest = t[at..].trim();
    let rest_low = rest.to_ascii_lowercase();
    // Where the name ends: at "that" (a routine called X that ...), a comma or colon, else after
    // 1 to 5 words.
    let mut cuts: Vec<usize> = Vec::new();
    if explicit {
        cuts.extend(
            [" that ", " which ", " to "]
                .iter()
                .filter_map(|w| rest_low.find(w)),
        );
        cuts.sort_unstable();
    }
    let comma = rest
        .find([',', ':'])
        .filter(|i| rest[..*i].split_whitespace().count() <= 5);
    cuts.extend(comma);
    if comma.is_none() {
        cuts.extend(rest.match_indices(' ').map(|(i, _)| i).take(5));
    }
    let mut unclear = None;
    for c in cuts {
        let name = plain(rest[..c].trim_matches(['"', '\'', '“', '”', ' ']));
        let mut what = rest[c..].trim_start_matches([',', ':', ' ', '"', '”']);
        for filler in [
            "then ",
            "that ",
            "which ",
            "to ",
            "i want you to ",
            "you should ",
            "please ",
        ] {
            if what
                .get(..filler.len())
                .is_some_and(|p| p.eq_ignore_ascii_case(filler))
            {
                what = what[filler.len()..].trim();
            }
        }
        if name.is_empty() || what.is_empty() {
            continue;
        }
        // Guessing where the name ends: only before a command word.
        if comma != Some(c) && !starts_step(what) {
            continue;
        }
        match split_steps(what) {
            Ok(steps) => return Some(Ask::Create { name, steps }),
            Err((bad, some)) if explicit || some => {
                unclear.get_or_insert(bad);
            }
            Err(_) => {}
        }
    }
    unclear.map(Ask::Unclear)
}

fn starts_step(what: &str) -> bool {
    let w = what
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_lowercase();
    let w = w.trim_end_matches(',');
    let verb = |w: &str| {
        crate::commands::STEP_VERBS.contains(&w)
            || matches!(
                w,
                "say"
                    | "set"
                    | "dim"
                    | "brighten"
                    | "lock"
                    | "turn"
                    | "unmute"
                    | "take"
                    | "skip"
                    | "stop"
                    | "resume"
                    | "increase"
                    | "decrease"
                    | "lower"
                    | "raise"
                    | "remind"
                    | "tell"
                    | "what"
                    | "what's"
                    | "check"
                    | "bring"
                    | "make"
            )
    };
    verb(w) || w.strip_suffix('s').is_some_and(verb)
}

/// The step as written, or with "dims the screen" turned into "dim the screen".
fn as_step(p: &str) -> Option<String> {
    if step(p).is_some() {
        return Some(p.to_string());
    }
    let (verb, rest) = p.split_once(' ')?;
    let plain_verb = format!("{} {rest}", verb.strip_suffix('s')?);
    step(&plain_verb).is_some().then_some(plain_verb)
}

/// "dim the screen and pause the music" → one command per step, or the part that isn't one and
/// whether any other part was.
fn split_steps(what: &str) -> Result<Vec<String>, (String, bool)> {
    // "open notepad and type hello" is one action and stays whole; "dim the screen and pause the
    // music" or "say bye and lock the pc" is better as separate lines, if every part is a step.
    let whole = as_step(what.trim());
    if let Some(s) = &whole
        && matches!(step(s), Some(Do::Run(v)) if v.len() == 1)
    {
        return Ok(vec![s.clone()]);
    }
    let mut s = what.to_string();
    for j in [
        ", and then ",
        " and then ",
        ", then ",
        " then ",
        ", and ",
        " and ",
        ", ",
    ] {
        s = s.replace(j, "\n");
    }
    let parts: Vec<&str> = s.lines().map(str::trim).filter(|p| !p.is_empty()).collect();
    let steps: Vec<Option<String>> = parts.iter().map(|p| as_step(p)).collect();
    match steps.iter().position(Option::is_none) {
        None => Ok(steps.into_iter().flatten().collect()),
        Some(_) if whole.is_some() => Ok(whole.into_iter().collect()),
        Some(i) => Err((parts[i].to_string(), steps.iter().any(Option::is_some))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    /// December 2026; the 21st is a Monday.
    fn at(d: u32, h: u32, m: u32) -> DateTime<Local> {
        Local.with_ymd_and_hms(2026, 12, d, h, m, 0).unwrap()
    }

    fn routine(name: &str, steps: &[&str]) -> Routine {
        Routine {
            name: name.into(),
            steps: steps.iter().map(|s| s.to_string()).collect(),
            ..Routine::default()
        }
    }

    #[test]
    fn starters_are_valid_and_can_be_deleted_for_good() {
        for mut r in starters() {
            check(&mut r).unwrap();
        }
        let d = tempfile::tempdir().unwrap();
        assert_eq!(load(d.path()).unwrap().len(), 2);
        for r in starters() {
            delete(d.path(), &r.name).unwrap();
        }
        assert!(load(d.path()).unwrap().is_empty());
    }

    #[test]
    fn saying_the_name_runs_it_and_nothing_else_does() {
        let all = starters();
        for t in [
            "Good night.",
            "good night, Neo!",
            "Hey Neo, good night",
            "run good night",
            "start the good night routine",
            "[routine] good night",
        ] {
            assert!(
                matches!(ask(t, &all), Some(Ask::Run(r)) if r.name == "good night"),
                "{t}"
            );
        }
        for t in [
            "I had a good night",
            "good night moon is a nice book",
            "when I say hello, what do you think?",
            "run a search for routines",
            "play some music",
            "what time is it",
        ] {
            assert_eq!(ask(t, &all), None, "{t}");
        }
        assert_eq!(ask("What routines do I have?", &all), Some(Ask::List));
    }

    #[test]
    fn made_by_voice() {
        let make = |t: &str| match ask(t, &starters()) {
            Some(Ask::Create { name, steps }) => (name, steps),
            x => panic!("{t}: {x:?}"),
        };
        for t in [
            "When I say movie time, dim the screen and pause the music.",
            "when I say movie time dim the screen and pause the music",
            "Neo, create a routine called movie time that dims the screen, then pauses the music",
            "make a new routine called movie time: dim the screen, pause the music",
        ] {
            let (name, steps) = make(t);
            assert_eq!(name, "movie time", "{t}");
            assert_eq!(steps, ["dim the screen", "pause the music"], "{t}");
        }
        assert_eq!(
            make("When I say bye, say see you and lock the pc").1,
            ["say see you", "lock the pc"]
        );
        assert_eq!(
            make("When I say hi, say hello and welcome").1,
            ["say hello and welcome"]
        );
        assert_eq!(
            make("When I say notes, open notepad and type Hello There").1,
            ["open notepad and type Hello There"],
            "one command stays whole, capitals kept"
        );
        assert_eq!(
            ask(
                "When I say party, pause the music and make me a sandwich",
                &[]
            ),
            Some(Ask::Unclear("make me a sandwich".into()))
        );
    }

    #[test]
    fn scheduled_by_voice() {
        let all = starters();
        let week = vec![1, 2, 3, 4, 5, 6, 7];
        for (t, days, at) in [
            ("run good night every day at 11 pm", week.clone(), "23:00"),
            ("Run good night every night at 11.", week, "23:00"),
            (
                "run good night on weekdays at 10:30 pm",
                vec![1, 2, 3, 4, 5],
                "22:30",
            ),
            (
                "start good night every Friday and Saturday at midnight",
                vec![5, 6],
                "00:00",
            ),
        ] {
            assert_eq!(
                ask(t, &all),
                Some(Ask::Schedule {
                    name: "good night".into(),
                    days,
                    at: at.into()
                }),
                "{t}"
            );
        }
        assert_eq!(
            ask("run good night every day at 7", &all),
            None,
            "am or pm?"
        );
        assert_eq!(
            ask("stop running good night automatically", &all),
            Some(Ask::Unschedule("good night".into()))
        );
    }

    #[test]
    fn saving_checks_everything() {
        let d = tempfile::tempdir().unwrap();
        let put = |o: Option<&str>, r: Routine| put(d.path(), o, r, at(21, 12, 0));
        let r = put(None, routine(" Movie  Time! ", &["pause the music", " "])).unwrap();
        assert_eq!((r.name.as_str(), r.steps.len()), ("movie time", 1));
        for (bad, why) in [
            (routine("", &["pause"]), "no name"),
            (routine("lock the pc", &["pause"]), "a command"),
            (routine("stop", &["pause"]), "stop must stay stop"),
            (routine("x", &[]), "no steps"),
            (routine("x", &["write me a poem"]), "needs the model"),
            (routine("x", &["stop"]), "not an action"),
            (routine("movie time", &["pause"]), "taken"),
            (routine("good night", &["pause"]), "taken by a starter"),
        ] {
            assert!(put(None, bad).is_err(), "{why}");
        }
        let mut s = routine("film night", &["pause"]);
        s.days = vec![5, 5];
        assert!(put(None, s.clone()).is_err(), "days without a time");
        s.at = "21:05".into();
        let s = put(Some("movie time"), s).unwrap();
        assert_eq!(s.when(), "every Friday at 9:05 PM");
        let all = load(d.path()).unwrap();
        let names: Vec<_> = all.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(
            names,
            ["good night", "good morning", "film night"],
            "renamed in place"
        );
    }

    #[test]
    fn runs_once_at_its_time_and_never_late() {
        let d = tempfile::tempdir().unwrap();
        let mut r = routine("bedtime", &["lock the pc"]);
        (r.days, r.at) = (vec![1, 2], "22:30".into());
        put(d.path(), None, r.clone(), at(21, 12, 0)).unwrap();
        let due = |t| take_due(d.path(), t).unwrap();
        assert!(due(at(21, 22, 29)).is_empty());
        assert_eq!(due(at(21, 22, 31)), ["bedtime"]);
        assert!(due(at(21, 22, 32)).is_empty(), "once a day");
        assert!(due(at(22, 7, 0)).is_empty(), "not early");
        assert!(due(at(22, 22, 40)).is_empty(), "PC was asleep: skipped");
        assert!(due(at(23, 22, 30)).is_empty(), "Wednesday isn't chosen");
        assert_eq!(due(at(28, 22, 30)), ["bedtime"]);
        // Saved just after today's time: starts tomorrow, not now.
        put(d.path(), Some("bedtime"), r, at(21, 22, 31)).unwrap();
        assert!(due(at(21, 22, 32)).is_empty());
        assert_eq!(due(at(22, 22, 30)), ["bedtime"]);
    }
}
