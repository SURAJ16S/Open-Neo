//! Don't cut the user off. A pause ends an utterance, but people also pause to think: "open
//! the… calculator". When what was heard sounds unfinished, the loop waits a little for the rest
//! and treats both halves as one sentence.

use std::time::Duration;

/// Words a finished sentence practically never ends on.
const OPEN_WORDS: &[&str] = &[
    "the", "a", "an", "and", "or", "but", "because", "if", "so", "then", "my", "your", "his",
    "their", "our", "to", "of", "from", "with", "for", "into", "about", "than", "um", "uh", "uhm",
    "er", "erm", "hmm", "called", "named", "is", "are", "was", "were", "very",
];

/// Short words that end plenty of finished commands ("turn it on") but also start a trailing
/// phrase ("search for cats on"). Unfinished unless one of `PARTICLE_VERBS` came before.
const PARTICLES: &[&str] = &["in", "on", "at", "by"];
const PARTICLE_VERBS: &[&str] = &[
    "turn", "turned", "switch", "put", "log", "sign", "zoom", "hold", "come", "go", "move", "plug",
    "keep", "leave", "check", "what's", "is", "this", "that", "carry",
];

/// Commands that mean nothing without an object, when they are all that was said.
const BARE_STARTS: &[&str] = &[
    "open",
    "type",
    "write",
    "search",
    "search for",
    "click",
    "click on",
    "remind me",
    "set",
    "set a timer",
    "set a reminder",
    "tell me",
    "show me",
    "what is",
    "what's",
    "how do i",
    "i want",
    "i need",
    "can you",
    "could you",
    "please",
    "look up",
    "find",
    "call me",
];

/// How long to wait for the rest of the sentence, or `None` when it sounds finished.
pub fn wait_for_more(text: &str) -> Option<Duration> {
    let t = text.trim();
    let bare = t
        .trim_end_matches(|c: char| !c.is_alphanumeric())
        .to_lowercase();
    let words: Vec<&str> = bare
        .split(|c: char| !c.is_alphanumeric() && c != '\'')
        .filter(|w| !w.is_empty())
        .collect();
    let last = *words.last()?;
    // "What are you waiting for?", "who is it from?": the recognizer heard a question end.
    if t.ends_with(['?', '!']) {
        return None;
    }
    // "I think it's…", "open the –"
    let trails_off = t.ends_with("...") || t.ends_with(['…', '-', '–', '—']);
    let particle = PARTICLES.contains(&last)
        && words.len() > 1
        && !words.iter().any(|w| PARTICLE_VERBS.contains(w));
    if trails_off
        || OPEN_WORDS.contains(&last)
        || particle
        || BARE_STARTS.contains(&words.join(" ").as_str())
    {
        return Some(Duration::from_millis(1800));
    }
    t.ends_with(',').then(|| Duration::from_millis(1000))
}

/// Put two halves of one sentence together: "Open the." + "calculator." → "Open the calculator."
pub fn join(first: &str, second: &str) -> String {
    let a = first
        .trim()
        .trim_end_matches(['.', ',', '…', '-', '–', '—', ' ']);
    let b = second.trim();
    match (a.is_empty(), b.is_empty()) {
        (true, _) => b.to_string(),
        (_, true) => a.to_string(),
        _ => format!("{a} {b}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_when_the_sentence_is_left_hanging() {
        for t in [
            "Open the",
            "Open the.",
            "Search YouTube.com and",
            "Remind me to",
            "Remind me",
            "I was thinking about...",
            "What I want is um",
            "Search for cats on",
            "Open Chrome,",
            "Type",
            "Tell me about my",
        ] {
            assert!(wait_for_more(t).is_some(), "{t:?} is unfinished");
        }
    }

    #[test]
    fn finished_sentences_are_not_delayed() {
        for t in [
            "Scroll down.",
            "Open Notepad.",
            "Turn it on.",
            "Turn the Wi-Fi on",
            "What time is it?",
            "Who is it from?",
            "Stop.",
            "Yes",
            "What's going on",
            "Close this window.",
            "How are you",
            "Set a timer for ten minutes",
            "",
        ] {
            assert!(wait_for_more(t).is_none(), "{t:?} is finished");
        }
    }

    #[test]
    fn halves_join_cleanly() {
        assert_eq!(join("Open the.", "calculator."), "Open the calculator.");
        assert_eq!(
            join("Open Chrome,", "and type hi"),
            "Open Chrome and type hi"
        );
        assert_eq!(join("", "hi"), "hi");
        assert_eq!(join("I think...", "it broke"), "I think it broke");
    }
}
