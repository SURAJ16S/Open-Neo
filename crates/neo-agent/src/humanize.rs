//! Make Neo sound like a person who did something, not a log line.
//!
//! A person who scrolls a page says "Okay." or nothing, never "Scrolled down." for the tenth time.
//! Short actions that worked get a short, varied confirmation (only after the tool reported
//! success and the check had no caveat); anything informative or doubtful is still spoken in full.

use std::sync::atomic::{AtomicUsize, Ordering};

/// Actions whose result is obvious to the user once it happened.
const QUIET: &[&str] = &[
    "input.scroll",
    "input.keys",
    "media.control",
    "window.arrange",
    "window.control",
    "nav.go",
    "ui.click",
    "ui.numbers",
    "screen.click",
    "system.lock",
    "input.erase",
    "input.type",
    "text.edit",
];

/// Words in a result that mean "not sure it worked": always spoken.
const CAVEATS: &[&str] = &[
    "nothing", "can't", "cannot", "may not", "not sure", "couldn't", "didn't", "check it", "unable",
];

const DONE: &[&str] = &[
    "Done.",
    "Okay.",
    "There you go.",
    "All set.",
    "Got it.",
    "Sure.",
];

/// Said as soon as a slow action starts, so the user isn't left in silence.
const ACK: &[&str] = &[
    "Sure.",
    "On it.",
    "One moment.",
    "Okay.",
    "Right away.",
    "Let me do that.",
];

/// Tools that take a second or more, where an acknowledgement is welcome.
const SLOW: &[&str] = &[
    "app.type",
    "input.type",
    "web.search",
    "web.read",
    "files.zip",
    "files.unzip",
    "weather.get",
    "vision.look",
    "screen.read",
    "apps.open",
    "radio.set",
    "pc.switch",
    "convert.currency",
];

/// Said when an answer is taking a moment and nothing has been said yet.
const THINKING: &[&str] = &[
    "Hmm, let me think.",
    "Let me see.",
    "Hmm, one second.",
    "Good question, hang on.",
    "Let me think about that.",
];
/// Said once when something takes many seconds.
const BUSY: &[&str] = &[
    "Still on it.",
    "Nearly there, I think.",
    "This one's taking a bit.",
];
/// What Neo says when woken without a command.
const WAKE: &[&str] = &["Yes?", "I'm here.", "Go ahead.", "What's up?"];
const WAKE_NIGHT: &[&str] = &["Still up? Go on.", "I'm here.", "Yes?"];

static LAST_THINKING: AtomicUsize = AtomicUsize::new(usize::MAX);
static LAST_BUSY: AtomicUsize = AtomicUsize::new(usize::MAX);
static LAST_WAKE: AtomicUsize = AtomicUsize::new(usize::MAX);
static LAST_DONE: AtomicUsize = AtomicUsize::new(usize::MAX);
static LAST_ACK: AtomicUsize = AtomicUsize::new(usize::MAX);

/// A pseudo-random entry that is never the one used last time.
fn pick(pool: &'static [&'static str], last: &AtomicUsize) -> &'static str {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos() as usize)
        .unwrap_or(0);
    let mut i = (now / 13) % pool.len();
    if i == last.load(Ordering::Relaxed) {
        i = (i + 1) % pool.len();
    }
    last.store(i, Ordering::Relaxed);
    pool[i]
}

/// A short confirmation to say instead of `summary`, when the action is simple and clearly worked.
pub fn confirmation(tool: &str, ok: bool, summary: &str) -> Option<String> {
    if !ok || !QUIET.contains(&tool) {
        return None;
    }
    let s = summary.to_lowercase();
    if s.contains("already") {
        return None; // "Chrome is already maximized": worth saying
    }
    if CAVEATS.iter().any(|c| s.contains(c)) {
        return None;
    }
    Some(pick(DONE, &LAST_DONE).to_string())
}

/// A short acknowledgement to say when `tool` starts, if it is a slow one.
pub fn acknowledgement(tool: &str) -> Option<&'static str> {
    SLOW.contains(&tool).then(|| pick(ACK, &LAST_ACK))
}

pub fn thinking() -> &'static str {
    pick(THINKING, &LAST_THINKING)
}

pub fn still_busy() -> &'static str {
    pick(BUSY, &LAST_BUSY)
}

pub fn wake_reply() -> &'static str {
    use chrono::Timelike;
    let night = chrono::Local::now().hour() < 5;
    pick(if night { WAKE_NIGHT } else { WAKE }, &LAST_WAKE)
}

pub fn is_wake_reply(s: &str) -> bool {
    WAKE.contains(&s) || WAKE_NIGHT.contains(&s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simple_successes_get_a_short_varied_reply() {
        let a = confirmation("input.scroll", true, "Scrolled down.").unwrap();
        assert!(DONE.contains(&a.as_str()));
        let seen: std::collections::HashSet<String> = (0..12)
            .filter_map(|_| confirmation("nav.go", true, "Went back."))
            .collect();
        assert!(seen.len() >= 3, "{seen:?}");
        // Never the same twice in a row.
        let mut last = String::new();
        for _ in 0..20 {
            let c = confirmation("ui.click", true, "Pressed it.").unwrap();
            assert_ne!(c, last);
            last = c;
        }
    }

    #[test]
    fn doubt_failure_and_answers_are_spoken_in_full() {
        assert!(confirmation("ui.click", false, "Clicked.").is_none());
        assert!(confirmation("nav.go", true, "Nothing on the screen changed.").is_none());
        assert!(confirmation("screen.click", true, "It may not have worked.").is_none());
        assert!(confirmation("time.now", true, "It is 5 pm.").is_none());
        assert!(confirmation("web.search", true, "Top result...").is_none());
    }

    #[test]
    fn slow_tools_are_acknowledged_and_quick_ones_are_not() {
        assert!(acknowledgement("app.type").is_some());
        assert!(acknowledgement("input.scroll").is_none());
    }
}
