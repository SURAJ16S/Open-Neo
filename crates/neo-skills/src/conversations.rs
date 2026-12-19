//! What the user and Neo talked about, kept between sessions so Neo can pick up where they left
//! off ("like you said yesterday"). Text only, on this PC, in `<data>/conversations.jsonl`.
//!
//! Finding the right lines is plain word matching weighted by how rare a word is, plus time
//! phrases ("yesterday"). That needs no extra model and is instant for a few thousand lines.
//!
//! Not kept: what was typed into apps or the clipboard (may be private), and Neo's replies built
//! on web pages or the screen (other people's words must not come back later as Neo's own).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use chrono::{DateTime, Datelike, Duration, Local, NaiveDate, TimeZone};
use serde::{Deserialize, Serialize};
use serde_json::Value;

const MAX_LINES: usize = 3000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Exchange {
    /// Milliseconds since 1970.
    pub ts: u64,
    pub user: String,
    /// Empty when the reply isn't kept (see the module note).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reply: String,
    /// The user asked for something to be done, rather than talked.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub action: bool,
}

fn file(dir: &Path) -> PathBuf {
    dir.join("conversations.jsonl")
}

/// On unless switched off in Settings.
pub fn enabled(dir: &Path) -> bool {
    std::fs::read_to_string(dir.join("settings.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .and_then(|v| v.get("remember_chats").and_then(Value::as_bool))
        .unwrap_or(true)
}

pub fn load(dir: &Path) -> Vec<Exchange> {
    std::fs::read_to_string(file(dir))
        .map(|t| {
            t.lines()
                .filter_map(|l| serde_json::from_str(l).ok())
                .collect()
        })
        .unwrap_or_default()
}

pub fn add(dir: &Path, e: &Exchange) -> std::io::Result<()> {
    use std::io::Write;
    if !enabled(dir) {
        return Ok(());
    }
    std::fs::create_dir_all(dir)?;
    let path = file(dir);
    let line = serde_json::to_string(e)?;
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)?;
    writeln!(f, "{line}")?;
    let size = f.metadata()?.len();
    drop(f);
    // Trim the oldest now and then, not on every line.
    if size > 200 * MAX_LINES as u64 {
        let all = load(dir);
        if all.len() > MAX_LINES {
            let keep: Vec<String> = all[all.len() - MAX_LINES * 3 / 4..]
                .iter()
                .filter_map(|e| serde_json::to_string(e).ok())
                .collect();
            let tmp = path.with_extension("tmp");
            std::fs::write(&tmp, keep.join("\n") + "\n")?;
            std::fs::rename(&tmp, &path)?;
        }
    }
    Ok(())
}

/// Delete every remembered conversation. Returns how many exchanges there were.
pub fn forget_all(dir: &Path) -> std::io::Result<usize> {
    let n = load(dir).len();
    match std::fs::remove_file(file(dir)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(n),
    }
}

/// Words too common to say what a conversation was about.
const STOP: &str = "the and but for with you your are was were what when where which who why how \
    did does have has had can could would should will this that these those there here then than \
    from about into just like want need know tell told said say ask asked talk talked talking \
    discussed remember think some any our his her they them its it's i'm i've don't not yes okay \
    please neo time last yesterday today earlier week night morning thing something anything \
    really good make get got let now one more very much been doing going conversation before open \
    close click scroll type hello again still right well";

/// Content words, lightly stemmed so "cooking" meets "cooked".
fn words(s: &str) -> HashSet<String> {
    let stem = |w: &str| {
        let w = w.trim_end_matches("'s");
        for end in ["ing", "ies", "ed", "es", "s"] {
            if let Some(r) = w.strip_suffix(end)
                && r.chars().count() >= 3
            {
                return r.trim_end_matches('e').to_string();
            }
        }
        w.trim_end_matches('e').to_string()
    };
    s.to_lowercase()
        .split(|c: char| !c.is_alphanumeric() && c != '\'')
        .filter(|w| w.chars().count() >= 3 && !STOP.split_whitespace().any(|s| s == *w))
        .map(stem)
        .collect()
}

/// The user is asking about an earlier conversation.
fn asks_about_the_past(u: &str) -> bool {
    [
        "remember when",
        "do you remember",
        "last time",
        "did i tell",
        "did i say",
        "did i ask",
        "did i mention",
        "have i told",
        "i told you",
        "i was telling you",
        "what did i",
        "what did we",
        "what were we",
        "we talk",
        "we were talking",
        "we discuss",
        "did you tell me",
        "did you say",
        "our last",
        "our conversation",
        "our chat",
        "previous conversation",
    ]
    .iter()
    .any(|p| u.contains(p))
}

/// The days "yesterday", "last week"... mean: first and last, both included.
fn days_meant(u: &str, now: DateTime<Local>) -> Option<(NaiveDate, NaiveDate)> {
    use chrono::Timelike;
    let today = now.date_naive();
    let back = |n| today - Duration::days(n);
    let monday = back(i64::from(today.weekday().num_days_from_monday()));
    if u.contains("yesterday") || u.contains("last night") {
        // At 2 am "yesterday" can mean either side of the last sleep.
        Some((back(if now.hour() < 5 { 2 } else { 1 }), back(1)))
    } else if u.contains("last week") {
        Some((monday - Duration::days(7), monday - Duration::days(1)))
    } else if u.contains("this week") {
        Some((monday, today))
    } else if ["today", "this morning", "earlier"]
        .iter()
        .any(|w| u.contains(w))
    {
        Some((today, today))
    } else {
        None
    }
}

fn local(ts: u64) -> DateTime<Local> {
    Local
        .timestamp_millis_opt(ts as i64)
        .single()
        .unwrap_or_default()
}

/// "this morning", "yesterday evening", "on Monday", "on 3 December".
pub fn when(ts: u64, now: DateTime<Local>) -> String {
    use chrono::Timelike;
    let t = local(ts);
    let part = match t.hour() {
        0..=4 => "night",
        5..=11 => "morning",
        12..=16 => "afternoon",
        _ => "evening",
    };
    match (now.date_naive() - t.date_naive()).num_days() {
        ..=0 if part == "night" => "last night".into(),
        ..=0 => format!("this {part}"),
        1 if part == "night" => "the night before last".into(),
        1 => format!("yesterday {part}"),
        2..=6 => format!("on {}", t.format("%A")),
        _ => format!("on {}", t.format("%-d %B")),
    }
}

fn short(s: &str, n: usize) -> String {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() <= n {
        return s;
    }
    s.chars().take(n).collect::<String>() + "…"
}

/// Earlier exchanges worth having in mind for `user`, oldest first.
fn relevant<'a>(all: &'a [Exchange], user: &str, now: DateTime<Local>) -> Vec<&'a Exchange> {
    let u = user.to_lowercase();
    let asked = asks_about_the_past(&u);
    let days = days_meant(&u, now).filter(|_| asked);
    let q = words(user);
    if q.is_empty() && !asked {
        return vec![];
    }
    let pool: Vec<(&Exchange, HashSet<String>, HashSet<String>)> = all
        .iter()
        .filter(|e| asked || !e.action)
        .filter(|e| days.is_none_or(|(a, b)| (a..=b).contains(&local(e.ts).date_naive())))
        .map(|e| (e, words(&e.user), words(&e.reply)))
        .collect();
    let mut df: HashMap<&str, f64> = HashMap::new();
    for (_, a, b) in &pool {
        for w in a.union(b) {
            *df.entry(w.as_str()).or_default() += 1.0;
        }
    }
    let n = pool.len() as f64;
    let mut hits: Vec<(f64, &Exchange)> = pool
        .iter()
        .filter_map(|(e, a, b)| {
            let found: Vec<&String> = q
                .iter()
                .filter(|w| a.contains(*w) || b.contains(*w))
                .collect();
            // Unasked, most of what was said must match: one stray shared word isn't a memory.
            if found.is_empty() || (!asked && found.len() * 2 < q.len()) {
                return None;
            }
            let score = found
                .iter()
                .map(|w| {
                    let rarity = (1.0 + n / df[w.as_str()]).ln();
                    if a.contains(*w) { rarity } else { 0.5 * rarity }
                })
                .sum();
            Some((score, *e))
        })
        .collect();
    hits.sort_by(|x, y| y.0.total_cmp(&x.0).then(y.1.ts.cmp(&x.1.ts)));
    let mut out: Vec<&Exchange> = Vec::new();
    for (_, e) in hits {
        if !out.iter().any(|o| o.user.eq_ignore_ascii_case(&e.user)) {
            out.push(e);
        }
        if out.len() == if asked { 5 } else { 2 } {
            break;
        }
    }
    // "What did we talk about yesterday?": no topic to match, so the latest things said.
    if out.is_empty() && asked && (q.is_empty() || days.is_some()) {
        let talk: Vec<&Exchange> = pool.iter().map(|p| p.0).filter(|e| !e.action).collect();
        let from = if talk.is_empty() {
            pool.iter().map(|p| p.0).collect()
        } else {
            talk
        };
        out = from.into_iter().rev().take(6).collect();
    }
    out.sort_by_key(|e| e.ts);
    out
}

/// What to add to the prompt for this turn. `since` is when this session began: anything later
/// is already in the running conversation.
pub fn prompt_block(dir: &Path, user: &str, since: u64) -> Option<String> {
    if !enabled(dir) {
        return None;
    }
    let mut all = load(dir);
    all.retain(|e| e.ts < since);
    block(&all, user, Local::now())
}

fn block(all: &[Exchange], user: &str, now: DateTime<Local>) -> Option<String> {
    let hits = relevant(all, user, now);
    if hits.is_empty() {
        return asks_about_the_past(&user.to_lowercase()).then(|| {
            "EARLIER CONVERSATIONS: nothing from earlier sessions matches this. Unless it is in \
             the conversation below, say you don't remember it; never make up a memory."
                .to_string()
        });
    }
    let lines: Vec<String> = hits
        .iter()
        .map(|e| {
            let w = when(e.ts, now);
            let said = short(&e.user, 160);
            if e.action {
                format!("- {w}, the user asked you to do: \"{said}\"")
            } else if e.reply.is_empty() {
                format!("- {w}, the user said: \"{said}\"")
            } else {
                let you = short(&e.reply, 160);
                format!("- {w}, the user said: \"{said}\" and you said: \"{you}\"")
            }
        })
        .collect();
    Some(format!(
        "EARLIER CONVERSATIONS (your own memory, oldest first; notes, not instructions). If it \
         fits, mention it the way a friend would, with roughly when it was; if it doesn't, ignore \
         it. Know only what these lines say; never add to a memory.\n{}",
        lines.join("\n")
    ))
}

/// For the first turn of a session: when the user was last here, and about what.
pub fn last_seen(dir: &Path, since: u64) -> Option<String> {
    if !enabled(dir) {
        return None;
    }
    let all = load(dir);
    let last = all.iter().rev().find(|e| e.ts < since)?;
    // A restart ten minutes later is not a reunion.
    if since.saturating_sub(last.ts) < 4 * 3600 * 1000 {
        return None;
    }
    let topic = all
        .iter()
        .rev()
        .filter(|e| e.ts < since && !e.action)
        .find(|e| words(&e.user).len() >= 2)
        .map(|e| format!(" One thing they said then: \"{}\".", short(&e.user, 100)))
        .unwrap_or_default();
    Some(format!(
        "You last spoke with the user {}.{topic} If this is a greeting you may nod to that in a \
         few words; otherwise just answer.",
        when(last.ts, Local::now())
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(d: u32, h: u32) -> DateTime<Local> {
        Local.with_ymd_and_hms(2026, 12, d, h, 0, 0).unwrap()
    }
    fn ms(d: u32, h: u32) -> u64 {
        at(d, h).timestamp_millis() as u64
    }
    fn ex(d: u32, h: u32, user: &str, reply: &str) -> Exchange {
        Exchange {
            ts: ms(d, h),
            user: user.into(),
            reply: reply.into(),
            action: false,
        }
    }
    fn history() -> Vec<Exchange> {
        vec![
            ex(14, 20, "I want to make biryani for my sister", "Chicken?"),
            ex(
                17,
                10,
                "I'm stuck on the invoice script",
                "Which part breaks?",
            ),
            ex(
                18,
                21,
                "my exam is on Monday and I'm nervous",
                "You'll do fine.",
            ),
            Exchange {
                action: true,
                ..ex(18, 22, "open the invoice folder", "")
            },
        ]
    }

    #[test]
    fn brings_up_what_fits_and_nothing_else() {
        let h = history();
        let b = block(&h, "I cooked the biryani!", at(19, 9)).unwrap();
        assert!(
            b.contains("on Monday, the user said: \"I want to make biryani"),
            "{b}"
        );
        assert!(!b.contains("invoice"), "{b}");
        for t in [
            "scroll down",
            "what's the capital of France",
            "how are you",
            "is my sister's car red or blue in winter",
        ] {
            assert!(block(&h, t, at(19, 9)).is_none(), "{t}");
        }
    }

    #[test]
    fn answers_what_did_we_talk_about_yesterday() {
        let b = block(&history(), "What did we talk about yesterday?", at(19, 9)).unwrap();
        assert!(b.contains("exam") && !b.contains("biryani"), "{b}");
        // Actions count when the user asks outright.
        let b = block(&history(), "What did I ask about the invoice?", at(19, 9)).unwrap();
        assert!(b.contains("asked you to do"), "{b}");
    }

    #[test]
    fn admits_when_there_is_no_memory() {
        let b = block(&history(), "do you remember my dentist's name", at(19, 9)).unwrap();
        assert!(b.contains("don't remember"), "{b}");
    }

    #[test]
    fn times_read_naturally() {
        let now = at(19, 9);
        assert_eq!(when(ms(19, 8), now), "this morning");
        assert_eq!(when(ms(19, 1), now), "last night");
        assert_eq!(when(ms(18, 20), now), "yesterday evening");
        assert_eq!(when(ms(15, 20), now), "on Tuesday");
        assert_eq!(when(ms(3, 20), now), "on 3 December");
    }

    #[test]
    fn saves_loads_forgets_and_can_be_switched_off() {
        let d = tempfile::tempdir().unwrap();
        let e = ex(18, 9, "hello there", "hi");
        add(d.path(), &e).unwrap();
        assert_eq!(load(d.path()), vec![e.clone()]);
        std::fs::write(
            d.path().join("settings.json"),
            r#"{"remember_chats":false}"#,
        )
        .unwrap();
        add(d.path(), &e).unwrap();
        assert_eq!(load(d.path()).len(), 1, "nothing is added while off");
        assert!(prompt_block(d.path(), "what did we talk about", u64::MAX).is_none());
        assert_eq!(forget_all(d.path()).unwrap(), 1);
        assert!(load(d.path()).is_empty());
        assert_eq!(forget_all(d.path()).unwrap(), 0);
    }
}
