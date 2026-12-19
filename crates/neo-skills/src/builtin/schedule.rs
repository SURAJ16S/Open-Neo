//! Timers and reminders that persist across restarts (MVP story 5). The orchestrator
//! polls [`take_due`] and announces what fired.

use std::path::Path;

use async_trait::async_trait;
use chrono::{DateTime, Datelike, Local, NaiveTime, TimeZone};
use neo_core::Tier;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::spec;
use crate::store::JsonStore;
use crate::{Tool, ToolCtx, ToolError, ToolOutput, ToolResult, ToolSpec, arg_str};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Timer,
    Reminder,
    Alarm,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DueItem {
    pub id: String,
    pub kind: Kind,
    pub label: String,
    pub due_ms: u64,
    /// Repeats on these days (1 = Monday ... 7 = Sunday); empty = once.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub days: Vec<u8>,
    /// An alarm nobody has answered yet rings again: how many times it already has.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub ring: u8,
}

fn is_zero(n: &u8) -> bool {
    *n == 0
}

/// An alarm rings this often, this many times, until someone answers it.
const RING_EVERY_MS: u64 = 30_000;
const RINGS: u8 = 20;
/// The PC was off or asleep: later than this, an alarm is mentioned but doesn't ring.
pub const TOO_LATE_MS: u64 = 10 * 60_000;

const DAY_NAMES: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];

/// "every day", "weekdays", "on weekends", "every Monday and Friday", "every night" → day numbers.
pub fn parse_days(text: &str) -> Option<Vec<u8>> {
    let (mut named, mut all) = (Vec::new(), false);
    for w in text
        .to_lowercase()
        .split(|c: char| !c.is_alphabetic())
        .filter(|w| !w.is_empty())
    {
        match w {
            "every" | "each" | "on" | "and" | "all" => {}
            "day" | "daily" | "everyday" | "days" | "morning" | "evening" | "night"
            | "afternoon" => all = true,
            "weekday" | "weekdays" => named.extend(1..=5),
            "weekend" | "weekends" => named.extend(6..=7),
            _ => {
                let w = w.strip_suffix('s').unwrap_or(w);
                let i = DAY_NAMES.iter().position(|d| d.to_lowercase() == w)?;
                named.push(i as u8 + 1);
            }
        }
    }
    // "every Monday morning" names a day: "morning" doesn't widen it to all of them.
    if named.is_empty() && all {
        named.extend(1..=7);
    }
    named.sort_unstable();
    named.dedup();
    (!named.is_empty()).then_some(named)
}

/// "every day", "every weekday", "every Monday and Friday".
pub fn days_text(days: &[u8]) -> String {
    match days {
        [1, 2, 3, 4, 5, 6, 7] => "every day".into(),
        [1, 2, 3, 4, 5] => "every weekday".into(),
        [6, 7] => "every weekend".into(),
        _ => {
            let names: Vec<&str> = days
                .iter()
                .filter_map(|d| DAY_NAMES.get((*d as usize).wrapping_sub(1)).copied())
                .collect();
            format!("every {}", names.join(" and "))
        }
    }
}

/// The next time after `now_ms` at the same clock time as `from_ms`, on one of `days`.
fn next_on(days: &[u8], from_ms: u64, now_ms: u64) -> Option<u64> {
    let local = |ms: u64| Local.timestamp_millis_opt(ms as i64).single();
    let time = local(from_ms)?.time();
    let today = local(now_ms)?.date_naive();
    (0..=8i64).find_map(|n| {
        let d = today + chrono::Duration::days(n);
        if !days.contains(&(d.weekday().number_from_monday() as u8)) {
            return None;
        }
        let t = Local.from_local_datetime(&d.and_time(time)).earliest()?;
        let ms = t.timestamp_millis() as u64;
        (ms > now_ms).then_some(ms)
    })
}

fn store(dir: &Path) -> JsonStore<Vec<DueItem>> {
    JsonStore::new(dir, "schedule.json")
}

/// Remove and return everything due at or before `now_ms`.
pub fn take_due(dir: &Path, now_ms: u64) -> ToolResult<Vec<DueItem>> {
    let s = store(dir);
    let items = s.load()?;
    if !items.iter().any(|i| i.due_ms <= now_ms) {
        return Ok(vec![]);
    }
    let (due, mut rest): (Vec<_>, Vec<_>) = items.into_iter().partition(|i| i.due_ms <= now_ms);
    for i in &due {
        // Repeating ones go back in for their next day.
        if let Some(due_ms) = next_on(&i.days, i.due_ms, now_ms) {
            rest.push(DueItem {
                due_ms,
                ..i.clone()
            });
        }
        if i.kind == Kind::Alarm && i.ring < RINGS && now_ms - i.due_ms < TOO_LATE_MS {
            rest.push(DueItem {
                id: format!("{}-ring", i.id.trim_end_matches("-ring")),
                due_ms: now_ms + RING_EVERY_MS,
                days: vec![],
                ring: i.ring + 1,
                ..i.clone()
            });
        }
    }
    rest.sort_by_key(|i| i.due_ms);
    s.save(&rest)?;
    Ok(due)
}

/// Everything still to come, soonest first.
pub fn pending(dir: &Path) -> ToolResult<Vec<DueItem>> {
    let mut all = store(dir).load()?;
    all.retain(|i| i.ring == 0);
    Ok(all)
}

/// The alarm ringing now, if any.
pub fn ringing(dir: &Path) -> Option<DueItem> {
    let all = store(dir).load().ok()?;
    all.into_iter().find(|i| i.ring > 0)
}

/// Stop the ringing; with `snooze` minutes, ring once more after that long.
pub fn answer(dir: &Path, snooze: Option<f64>) -> ToolResult<()> {
    let Some(now) = ringing(dir) else {
        return Ok(());
    };
    store(dir).update(|v| v.retain(|i| i.ring == 0))?;
    if let Some(m) = snooze {
        let due = neo_core::now_ms() + (m * 60_000.0) as u64;
        add(dir, Kind::Alarm, now.label, due, vec![])?;
    }
    Ok(())
}

/// Remove one by its id (Settings > Routines).
pub fn remove(dir: &Path, id: &str) -> ToolResult<()> {
    store(dir).update(|v| v.retain(|i| i.id != id))
}

fn add(dir: &Path, kind: Kind, label: String, due_ms: u64, days: Vec<u8>) -> ToolResult<DueItem> {
    let item = DueItem {
        id: uuid::Uuid::new_v4().to_string()[..8].to_string(),
        kind,
        label,
        due_ms,
        days,
        ring: 0,
    };
    store(dir).update(|v| {
        v.push(item.clone());
        v.sort_by_key(|i| i.due_ms);
    })?;
    Ok(item)
}

pub fn fmt_local(ms: u64) -> String {
    Local
        .timestamp_millis_opt(ms as i64)
        .single()
        .map(|t| t.format("%-I:%M %p").to_string())
        .unwrap_or_default()
}

fn fmt_duration(minutes: f64) -> String {
    let secs = (minutes * 60.0).round() as u64;
    match (secs / 3600, (secs % 3600) / 60, secs % 60) {
        (0, 0, s) => format!("{s} seconds"),
        (0, m, 0) => format!("{m} minute{}", if m == 1 { "" } else { "s" }),
        (0, m, s) => format!("{m} min {s} s"),
        (h, 0, _) => format!("{h} hour{}", if h == 1 { "" } else { "s" }),
        (h, m, _) => format!("{h} h {m} min"),
    }
}

/// "6 pm", "6:30pm", "18:00", "noon" → the next occurrence after `now`.
pub fn parse_clock(text: &str, now: DateTime<Local>) -> Option<DateTime<Local>> {
    let t = text.trim().to_lowercase().replace('.', "");
    let t = t.as_str();
    let (h, m) = match t {
        "noon" | "midday" => (12, 0),
        "midnight" => (0, 0),
        _ => {
            let (num, pm, am) = if let Some(n) = t.strip_suffix("pm") {
                (n.trim(), true, false)
            } else if let Some(n) = t.strip_suffix("am") {
                (n.trim(), false, true)
            } else {
                (t, false, false)
            };
            let (h, m) = match num.split_once(':') {
                Some((h, m)) => (h.trim().parse::<u32>().ok()?, m.trim().parse::<u32>().ok()?),
                None => (num.parse::<u32>().ok()?, 0),
            };
            if (pm || am) && !(1..=12).contains(&h) {
                return None;
            }
            let h = match (pm, am, h) {
                (true, _, 12) => 12,
                (true, _, h) => h + 12,
                (_, true, 12) => 0,
                _ => h,
            };
            (h, m)
        }
    };
    let time = NaiveTime::from_hms_opt(h, m, 0)?;
    let today = now.date_naive().and_time(time);
    let candidate = Local.from_local_datetime(&today).earliest()?;
    Some(if candidate <= now {
        candidate + chrono::Duration::days(1)
    } else {
        candidate
    })
}

pub struct TimerSet(ToolSpec);
impl TimerSet {
    pub fn new() -> Self {
        Self(spec(
            "timer.set",
            Tier::Reversible,
            "Start a countdown timer. Survives restarts.",
            json!({
                "type": "object",
                "properties": {
                    "minutes": {"type": "number", "minimum": 0.05, "maximum": 1440},
                    "label": {"type": "string"}
                },
                "required": ["minutes"]
            }),
            &[
                "set a 20 minute timer",
                "timer for pasta 10 minutes",
                "focus timer 25 minutes",
            ],
        ))
    }
}

#[async_trait]
impl Tool for TimerSet {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn call(&self, args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        let minutes = args["minutes"].as_f64().unwrap_or(0.0);
        let label = args["label"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("Timer")
            .to_string();
        let due = neo_core::now_ms() + (minutes * 60_000.0) as u64;
        let item = add(&ctx.data_dir, Kind::Timer, label, due, vec![])?;
        Ok(ToolOutput {
            summary: format!(
                "Timer set for {}, done at {}.",
                fmt_duration(minutes),
                fmt_local(due)
            ),
            data: json!({ "id": item.id, "due_ms": due }),
            undo: Some(json!({ "id": item.id })),
            ..ToolOutput::text("")
        })
    }
    async fn undo(&self, receipt: &Value, ctx: &ToolCtx) -> ToolResult<()> {
        cancel(&ctx.data_dir, receipt)
    }
}

fn cancel(dir: &Path, receipt: &Value) -> ToolResult<()> {
    let id = receipt["id"].as_str().unwrap_or_default().to_string();
    store(dir).update(|v| v.retain(|i| i.id != id))
}

pub struct ReminderAdd(ToolSpec);
impl ReminderAdd {
    pub fn new() -> Self {
        Self(spec(
            "reminder.add",
            Tier::Reversible,
            "Remind the user about something at a clock time (`at`, like \"6 pm\" or \"18:30\") or after `in_minutes`. For a repeating reminder give `at` and `repeat`. Survives restarts.",
            json!({
                "type": "object",
                "properties": {
                    "text": {"type": "string", "minLength": 1, "description": "what to remind about"},
                    "at": {"type": "string", "description": "local clock time, e.g. 6 pm"},
                    "in_minutes": {"type": "number", "minimum": 0.05},
                    "repeat": {"type": "string", "description": "only if it repeats: every day, weekdays, weekends, or day names like monday and friday"}
                },
                "required": ["text"]
            }),
            &[
                "remind me at 6 pm to call Dad",
                "remind me in an hour to stretch",
                "remind me every day at 9 am to take my medicine",
            ],
        ))
    }
}

#[async_trait]
impl Tool for ReminderAdd {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn call(&self, args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        let text = arg_str(&args, "text")?.trim().to_string();
        let days = match args["repeat"].as_str().filter(|r| !r.trim().is_empty()) {
            Some(r) => parse_days(r).ok_or_else(|| {
                ToolError::InvalidArgs(format!(
                    "can't read the days `{r}`; use e.g. \"every day\", \"weekdays\" or \"monday\""
                ))
            })?,
            None => vec![],
        };
        if !days.is_empty() && args["at"].as_str().is_none() {
            return Err(ToolError::InvalidArgs(
                "a repeating reminder needs a clock time in `at`".into(),
            ));
        }
        let due_ms = match (args["at"].as_str(), args["in_minutes"].as_f64()) {
            (Some(at), _) => parse_clock(at, Local::now())
                .ok_or_else(|| {
                    ToolError::InvalidArgs(format!(
                        "can't read the time `{at}`; use e.g. \"6 pm\" or \"18:30\""
                    ))
                })?
                .timestamp_millis() as u64,
            (None, Some(m)) => neo_core::now_ms() + (m * 60_000.0) as u64,
            (None, None) => {
                return Err(ToolError::InvalidArgs(
                    "give either `at` or `in_minutes`".into(),
                ));
            }
        };
        let due_ms = if days.is_empty() {
            due_ms
        } else {
            next_on(&days, due_ms, neo_core::now_ms())
                .ok_or_else(|| ToolError::Failed("couldn't work out the next time".into()))?
        };
        let when = if days.is_empty() {
            String::new()
        } else {
            format!("{} ", days_text(&days))
        };
        let item = add(&ctx.data_dir, Kind::Reminder, text.clone(), due_ms, days)?;
        Ok(ToolOutput {
            summary: format!("I'll remind you to {text} {when}at {}.", fmt_local(due_ms)),
            data: json!({ "id": item.id, "due_ms": due_ms }),
            undo: Some(json!({ "id": item.id })),
            ..ToolOutput::text("")
        })
    }
    async fn undo(&self, receipt: &Value, ctx: &ToolCtx) -> ToolResult<()> {
        cancel(&ctx.data_dir, receipt)
    }
}

pub struct ReminderCancel(ToolSpec);
impl ReminderCancel {
    pub fn new() -> Self {
        Self(spec(
            "reminder.cancel",
            Tier::Reversible,
            "Cancel a pending reminder (one-time or repeating) by what it is about.",
            json!({
                "type": "object",
                "properties": {
                    "text": {"type": "string", "minLength": 1, "description": "words from the reminder, e.g. medicine"}
                },
                "required": ["text"]
            }),
            &[
                "stop reminding me to take my medicine",
                "cancel the reminder to call Dad",
            ],
        ))
    }
}

#[async_trait]
impl Tool for ReminderCancel {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn call(&self, args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        let words = |s: &str| -> Vec<String> {
            s.to_lowercase()
                .split(|c: char| !c.is_alphanumeric())
                .filter(|w| !matches!(*w, "" | "my" | "the" | "a" | "to"))
                .map(str::to_string)
                .collect()
        };
        let want = words(arg_str(&args, "text")?);
        let hits: Vec<DueItem> = pending(&ctx.data_dir)?
            .into_iter()
            .filter(|i| i.kind == Kind::Reminder && !want.is_empty())
            .filter(|i| {
                let have = words(&i.label);
                want.iter().all(|w| have.contains(w))
            })
            .collect();
        match hits.as_slice() {
            [] => Err(ToolError::Failed("I have no reminder about that".into())),
            [one] => {
                remove(&ctx.data_dir, &one.id)?;
                Ok(ToolOutput {
                    summary: format!("I won't remind you to {} any more.", one.label),
                    undo: Some(json!({ "item": one })),
                    ..ToolOutput::text("")
                })
            }
            many => {
                let names: Vec<&str> = many.iter().map(|i| i.label.as_str()).collect();
                Err(ToolError::Failed(format!(
                    "{} reminders match, which one: {}?",
                    many.len(),
                    names.join(", or ")
                )))
            }
        }
    }
    async fn undo(&self, receipt: &Value, ctx: &ToolCtx) -> ToolResult<()> {
        let item: DueItem = serde_json::from_value(receipt["item"].clone())
            .map_err(|e| ToolError::Failed(e.to_string()))?;
        store(&ctx.data_dir).update(|v| {
            v.push(item);
            v.sort_by_key(|i| i.due_ms);
        })
    }
}

/// "6:30" without am or pm: whichever comes first.
fn soonest(at: &str, now: DateTime<Local>) -> Option<DateTime<Local>> {
    let first = parse_clock(at, now)?;
    let t = at.trim().to_lowercase();
    let h = t
        .split(':')
        .next()
        .and_then(|h| h.trim().parse::<u32>().ok());
    // "18:30" and "0:15" can only mean one thing; so can anything with am, pm or noon in it.
    match h.filter(|h| (1..=12).contains(h)) {
        Some(_) if !t.ends_with('m') => [format!("{t} am"), format!("{t} pm")]
            .iter()
            .filter_map(|x| parse_clock(x, now))
            .min(),
        _ => Some(first),
    }
}

pub struct AlarmSet(ToolSpec);
impl AlarmSet {
    pub fn new() -> Self {
        let mut s = spec(
            "alarm.set",
            Tier::Reversible,
            "Set an alarm that rings until the user answers it, at a clock time or after some minutes. Use this for waking up; use reminder_add to be told about something.",
            json!({
                "type": "object",
                "properties": {
                    "at": {"type": "string", "description": "local clock time, e.g. 6:30 am"},
                    "in_minutes": {"type": "number", "minimum": 0.05, "maximum": 1440},
                    "tomorrow": {"type": "boolean", "description": "true if they said tomorrow"},
                    "repeat": {"type": "string", "description": "only if it repeats: every day, weekdays, weekends, or day names"},
                    "label": {"type": "string", "description": "what it is for, if said"}
                }
            }),
            &[
                "set an alarm for 6 am",
                "wake me up at 7 tomorrow",
                "set an alarm for 6:30 every weekday",
            ],
        );
        s.undoable = true;
        Self(s)
    }
}

#[async_trait]
impl Tool for AlarmSet {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn call(&self, args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        let bad = |s: String| ToolError::InvalidArgs(s);
        let now = Local::now();
        let days = match args["repeat"].as_str().filter(|r| !r.trim().is_empty()) {
            Some(r) => parse_days(r).ok_or_else(|| bad(format!("can't read the days `{r}`")))?,
            None => vec![],
        };
        let due = match (args["at"].as_str(), args["in_minutes"].as_f64()) {
            (Some(at), _) => {
                let unread = || bad(format!("can't read the time `{at}`; use e.g. \"6:30 am\""));
                let t = soonest(at, now).ok_or_else(unread)?;
                match args["tomorrow"] == true && t.date_naive() == now.date_naive() {
                    true => t + chrono::Duration::days(1),
                    false => t,
                }
            }
            (None, Some(m)) if days.is_empty() => {
                now + chrono::Duration::milliseconds((m * 60_000.0) as i64)
            }
            _ => return Err(bad("an alarm needs a clock time in `at`".into())),
        };
        let mut due_ms = due.timestamp_millis() as u64;
        if !days.is_empty() {
            due_ms = next_on(&days, due_ms, neo_core::now_ms())
                .ok_or_else(|| ToolError::Failed("couldn't work out the next time".into()))?;
        }
        let when = if !days.is_empty() {
            format!(" {}", days_text(&days))
        } else if due.date_naive() == now.date_naive() {
            " today".into()
        } else {
            " tomorrow".into()
        };
        let label = args["label"].as_str().unwrap_or("").trim().to_string();
        let item = add(&ctx.data_dir, Kind::Alarm, label, due_ms, days)?;
        Ok(ToolOutput {
            summary: format!("Alarm set for {}{when}.", fmt_local(due_ms)),
            data: json!({ "id": item.id, "due_ms": due_ms }),
            undo: Some(json!({ "id": item.id })),
            ..ToolOutput::text("")
        })
    }
    async fn undo(&self, receipt: &Value, ctx: &ToolCtx) -> ToolResult<()> {
        cancel(&ctx.data_dir, receipt)
    }
}

pub struct AlarmCancel(ToolSpec);
impl AlarmCancel {
    pub fn new() -> Self {
        let mut s = spec(
            "alarm.cancel",
            Tier::Reversible,
            "Cancel an alarm by its time, or every alarm with `all`.",
            json!({
                "type": "object",
                "properties": {
                    "at": {"type": "string", "description": "its time, e.g. 6 am"},
                    "all": {"type": "boolean"}
                }
            }),
            &[
                "cancel my alarm",
                "turn off the 6 am alarm",
                "delete all alarms",
            ],
        );
        s.undoable = true;
        Self(s)
    }
}

#[async_trait]
impl Tool for AlarmCancel {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn call(&self, args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        let clock = |t: DateTime<Local>| t.format("%-I:%M %p").to_string();
        let want: Vec<String> = match args["at"].as_str().filter(|a| !a.trim().is_empty()) {
            Some(at) => {
                let t = at.trim().to_lowercase();
                let both = [t.clone(), format!("{t} am"), format!("{t} pm")];
                let sure = t.ends_with('m') || t == "noon" || t == "midnight";
                both.iter()
                    .take(if sure { 1 } else { 3 })
                    .filter_map(|x| parse_clock(x, Local::now()).map(clock))
                    .collect()
            }
            None => vec![],
        };
        let hits: Vec<DueItem> = pending(&ctx.data_dir)?
            .into_iter()
            .filter(|i| i.kind == Kind::Alarm)
            .filter(|i| args["at"].is_null() || want.contains(&fmt_local(i.due_ms)))
            .collect();
        if hits.is_empty() {
            return Err(ToolError::Failed(match args["at"].as_str() {
                Some(at) => format!("there is no alarm for {at}"),
                None => "there are no alarms set".into(),
            }));
        }
        let times: Vec<String> = hits.iter().map(|i| fmt_local(i.due_ms)).collect();
        if hits.len() > 1 && args["all"] != true {
            return Err(ToolError::Failed(format!(
                "you have {} alarms, which one: {}?",
                hits.len(),
                times.join(", or ")
            )));
        }
        store(&ctx.data_dir).update(|v| v.retain(|i| !hits.iter().any(|h| h.id == i.id)))?;
        Ok(ToolOutput {
            summary: match times.as_slice() {
                [one] => format!("The {one} alarm is off."),
                many => format!("All {} alarms are off.", many.len()),
            },
            undo: Some(json!({ "items": hits })),
            ..ToolOutput::text("")
        })
    }
    async fn undo(&self, receipt: &Value, ctx: &ToolCtx) -> ToolResult<()> {
        let items: Vec<DueItem> = serde_json::from_value(receipt["items"].clone())
            .map_err(|e| ToolError::Failed(e.to_string()))?;
        store(&ctx.data_dir).update(|v| {
            v.extend(items);
            v.sort_by_key(|i| i.due_ms);
        })
    }
}

pub struct ScheduleList(ToolSpec);
impl ScheduleList {
    pub fn new() -> Self {
        Self(spec(
            "schedule.list",
            Tier::Benign,
            "List pending timers, reminders and alarms.",
            json!({"type": "object", "properties": {"only": {"enum": ["timer", "reminder", "alarm"]}}}),
            &["what timers do I have", "list my reminders"],
        ))
    }
}

#[async_trait]
impl Tool for ScheduleList {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn call(&self, args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        let only = args["only"].as_str();
        let mut items = pending(&ctx.data_dir)?;
        items.retain(|i| only.is_none_or(|k| json!(i.kind) == k));
        let summary = if items.is_empty() {
            match only {
                Some(k) => format!("You have no {k}s set."),
                None => "No timers, reminders or alarms.".to_string(),
            }
        } else {
            items
                .iter()
                .map(|i| {
                    let every = if i.days.is_empty() {
                        String::new()
                    } else {
                        format!(" {}", days_text(&i.days))
                    };
                    let at = fmt_local(i.due_ms);
                    let what = match i.label.is_empty() {
                        true => String::new(),
                        false => format!(": {}", i.label),
                    };
                    format!("- {:?}{every} at {at}{what}", i.kind)
                })
                .collect::<Vec<_>>()
                .join("\n")
        };
        Ok(ToolOutput::text(summary))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Timelike;

    fn at(h: u32, m: u32) -> DateTime<Local> {
        Local
            .from_local_datetime(
                &chrono::NaiveDate::from_ymd_opt(2026, 12, 17)
                    .unwrap()
                    .and_hms_opt(h, m, 0)
                    .unwrap(),
            )
            .unwrap()
    }

    #[test]
    fn clock_parsing() {
        let now = at(10, 0);
        let hm = |s: &str| {
            parse_clock(s, now).map(|t| (t.hour(), t.minute(), t.date_naive() > now.date_naive()))
        };
        assert_eq!(hm("6 pm"), Some((18, 0, false)));
        assert_eq!(hm("6:30PM"), Some((18, 30, false)));
        assert_eq!(hm("18:45"), Some((18, 45, false)));
        assert_eq!(hm("12 am"), Some((0, 0, true)));
        assert_eq!(hm("12 pm"), Some((12, 0, false)));
        assert_eq!(hm("9 am"), Some((9, 0, true)), "already past: tomorrow");
        assert_eq!(hm("noon"), Some((12, 0, false)));
        assert_eq!(hm("13 pm"), None);
        assert_eq!(hm("soon"), None);
    }

    #[test]
    fn durations_read_naturally() {
        assert_eq!(fmt_duration(20.0), "20 minutes");
        assert_eq!(fmt_duration(1.0), "1 minute");
        assert_eq!(fmt_duration(0.5), "30 seconds");
        assert_eq!(fmt_duration(90.0), "1 h 30 min");
    }

    #[tokio::test]
    async fn timers_persist_fire_and_undo() {
        let d = tempfile::tempdir().unwrap();
        let ctx = ToolCtx {
            data_dir: d.path().into(),
            fs_read_roots: vec![],
            dry_run: true,
        };
        let a = TimerSet::new()
            .call(json!({"minutes": 20}), &ctx)
            .await
            .unwrap();
        let b = ReminderAdd::new()
            .call(json!({"text": "call Dad", "in_minutes": 1}), &ctx)
            .await
            .unwrap();
        assert!(b.summary.starts_with("I'll remind you to call Dad"));
        assert!(take_due(d.path(), neo_core::now_ms()).unwrap().is_empty());
        let later = neo_core::now_ms() + 2 * 60_000;
        let due = take_due(d.path(), later).unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].label, "call Dad");
        assert!(take_due(d.path(), later).unwrap().is_empty(), "fires once");
        TimerSet::new()
            .undo(a.undo.as_ref().unwrap(), &ctx)
            .await
            .unwrap();
        assert!(take_due(d.path(), u64::MAX).unwrap().is_empty());
    }

    #[test]
    fn days_read_both_ways() {
        for (t, d) in [
            ("every day", "every day"),
            ("every morning", "every day"),
            ("on weekdays", "every weekday"),
            ("weekends", "every weekend"),
            ("every Monday and Friday", "every Monday and Friday"),
            ("every tuesday morning", "every Tuesday"),
            ("on Sundays", "every Sunday"),
        ] {
            assert_eq!(days_text(&parse_days(t).unwrap()), d, "{t}");
        }
        assert_eq!(parse_days("every other day"), None);
        assert_eq!(parse_days("on"), None);
    }

    #[tokio::test]
    async fn repeating_reminders_come_back_until_cancelled() {
        let d = tempfile::tempdir().unwrap();
        let ctx = ToolCtx {
            data_dir: d.path().into(),
            fs_read_roots: vec![],
            dry_run: true,
        };
        let r = ReminderAdd::new();
        let o = r
            .call(
                json!({"text": "take my medicine", "at": "9 am", "repeat": "weekdays"}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(
            o.summary.contains("every weekday at 9:00 AM"),
            "{}",
            o.summary
        );
        let first = pending(d.path()).unwrap()[0].due_ms;
        assert_eq!(take_due(d.path(), first).unwrap().len(), 1);
        assert!(
            take_due(d.path(), first).unwrap().is_empty(),
            "once each time"
        );
        // Off for a fortnight: one late reminder, then back on its days.
        let late = first + 14 * 86_400_000;
        assert_eq!(take_due(d.path(), late).unwrap().len(), 1);
        let next = pending(d.path()).unwrap()[0].due_ms;
        let t = Local.timestamp_millis_opt(next as i64).unwrap();
        assert!(next > late && t.hour() == 9 && t.weekday().number_from_monday() <= 5);

        let no_clock = json!({"text": "x", "in_minutes": 5, "repeat": "every day"});
        assert!(r.call(no_clock, &ctx).await.is_err());
        r.call(json!({"text": "call Dad", "at": "6 pm"}), &ctx)
            .await
            .unwrap();
        let c = ReminderCancel::new();
        assert!(c.call(json!({"text": "gym"}), &ctx).await.is_err());
        let o = c.call(json!({"text": "medicine"}), &ctx).await.unwrap();
        assert_eq!(pending(d.path()).unwrap().len(), 1);
        c.undo(&o.undo.unwrap(), &ctx).await.unwrap();
        assert_eq!(pending(d.path()).unwrap().len(), 2);
    }

    #[test]
    fn a_bare_hour_is_the_next_one() {
        let hm = |s: &str, h: u32| soonest(s, at(h, 0)).map(|t| (t.hour(), t.minute()));
        assert_eq!(hm("7", 15), Some((19, 0)));
        assert_eq!(hm("6:30", 22), Some((6, 30)));
        assert_eq!(hm("7 am", 15), Some((7, 0)));
        assert_eq!(hm("18:30", 5), Some((18, 30)));
        assert_eq!(hm("noon", 5), Some((12, 0)));
        assert_eq!(hm("12", 10), Some((12, 0)));
    }

    #[tokio::test]
    async fn alarms_ring_until_answered() {
        let d = tempfile::tempdir().unwrap();
        let ctx = ToolCtx {
            data_dir: d.path().into(),
            fs_read_roots: vec![],
            dry_run: false,
        };
        let (set, off) = (AlarmSet::new(), AlarmCancel::new());
        let a = json!({"at": "6:30 am", "repeat": "every day"});
        let o = set.call(a, &ctx).await.unwrap();
        assert_eq!(o.summary, "Alarm set for 6:30 AM every day.");
        let due = pending(d.path()).unwrap()[0].due_ms;
        // It rings, rings again half a minute later, and tomorrow's is still there.
        assert_eq!(take_due(d.path(), due).unwrap()[0].ring, 0);
        assert!(take_due(d.path(), due + 10_000).unwrap().is_empty());
        assert_eq!(take_due(d.path(), due + 31_000).unwrap()[0].ring, 1);
        assert_eq!(ringing(d.path()).unwrap().ring, 2);
        assert_eq!(pending(d.path()).unwrap().len(), 1, "rings are not listed");
        answer(d.path(), Some(10.0)).unwrap();
        assert!(ringing(d.path()).is_none());
        assert_eq!(
            pending(d.path()).unwrap().len(),
            2,
            "snoozed and tomorrow's"
        );
        // Nobody answers: it gives up in the end.
        let mut t = due + 86_400_000;
        let mut rang = 0;
        while !take_due(d.path(), t).unwrap().is_empty() {
            (rang, t) = (rang + 1, t + RING_EVERY_MS);
            assert!(rang < 40);
        }
        assert_eq!(rang, RINGS as i32 + 1);
        // The PC was off: said once, no ringing.
        let next = pending(d.path()).unwrap()[0].due_ms;
        assert_eq!(take_due(d.path(), next + TOO_LATE_MS).unwrap().len(), 1);
        assert!(ringing(d.path()).is_none());
        // Cancelling.
        set.call(json!({"at": "5 pm"}), &ctx).await.unwrap();
        assert!(off.call(json!({}), &ctx).await.is_err(), "which one");
        assert!(off.call(json!({"at": "9"}), &ctx).await.is_err());
        let o = off.call(json!({"at": "5"}), &ctx).await.unwrap();
        assert_eq!(o.summary, "The 5:00 PM alarm is off.");
        off.undo(&o.undo.unwrap(), &ctx).await.unwrap();
        off.call(json!({"all": true}), &ctx).await.unwrap();
        assert!(pending(d.path()).unwrap().is_empty());
        assert!(set.call(json!({}), &ctx).await.is_err());
    }

    #[tokio::test]
    async fn reminder_needs_a_time() {
        let d = tempfile::tempdir().unwrap();
        let ctx = ToolCtx {
            data_dir: d.path().into(),
            fs_read_roots: vec![],
            dry_run: true,
        };
        assert!(
            ReminderAdd::new()
                .call(json!({"text": "x"}), &ctx)
                .await
                .is_err()
        );
        assert!(
            ReminderAdd::new()
                .call(json!({"text": "x", "at": "whenever"}), &ctx)
                .await
                .is_err()
        );
    }
}
