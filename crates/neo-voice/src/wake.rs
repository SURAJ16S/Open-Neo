//! Wake phrase ("Hello Neo"): matching on Whisper transcripts.
//!
//! Neo sleeps until it hears the phrase, then stays awake. Matching is forgiving in the ways
//! speech recognition is unreliable: punctuation and case are ignored, any greeting works for
//! "hello" (hi, hey, hallo...), and "Neo" accepts the usual mishearings (Nio, Neyo, Neo's...).

/// Greetings that stand in for each other in a wake phrase.
const GREETINGS: &[&str] = &["hello", "hi", "hey", "hallo", "hullo", "helo", "ok", "okay"];
/// What a recognizer writes when it hears "Neo".
const NEO: &[&str] = &[
    "neo", "nio", "neyo", "neeo", "neos", "neo's", "nehow", "neoh", "milo", "nilo", "niel", "neil",
];
/// Phrases that put an awake Neo back to sleep.
const SLEEP: &[&str] = &[
    "go to sleep",
    "goodbye neo",
    "bye neo",
    "stop listening",
    "sleep neo",
    "good night neo",
];

fn words(s: &str) -> Vec<String> {
    s.to_lowercase()
        .split(|c: char| !(c.is_alphanumeric() || c == '\''))
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

fn same(phrase_word: &str, heard: &str) -> bool {
    phrase_word == heard
        || (GREETINGS.contains(&phrase_word) && GREETINGS.contains(&heard))
        || (NEO.contains(&phrase_word) && NEO.contains(&heard))
}

/// If `heard` contains the wake `phrase`, returns what was said after it (possibly empty).
pub fn match_wake(phrase: &str, heard: &str) -> Option<String> {
    let p = words(phrase);
    let h = words(heard);
    if p.is_empty() || h.len() < p.len() {
        return None;
    }
    (0..=h.len() - p.len())
        .find(|&i| p.iter().zip(&h[i..]).all(|(a, b)| same(a, b)))
        .map(|i| h[i + p.len()..].join(" "))
}

/// Whether an awake user is telling Neo to stop listening.
pub fn is_sleep_command(heard: &str) -> bool {
    let h = words(heard).join(" ");
    let h = h
        .trim_start_matches("neo ")
        .trim_start_matches("okay ")
        .trim();
    SLEEP
        .iter()
        .any(|s| h == *s || h == format!("{s} please") || h == format!("please {s}"))
}

/// How many times "stop" was said in one go, when the utterance is nothing but stops and
/// politeness: "please stop please stop please stop" = 3, "stop" = 1, "stop the music" = 0.
pub fn stop_repeats(heard: &str) -> usize {
    let t = heard.to_lowercase();
    let mut n = 0;
    for w in t
        .split(|c: char| !c.is_alphanumeric() && c != '\'')
        .filter(|w| !w.is_empty())
    {
        match w {
            "stop" | "stops" => n += 1,
            "please" | "pls" | "plz" | "neo" | "hey" | "okay" | "ok" | "now" | "it" | "just" => {}
            _ => return 0,
        }
    }
    n
}

/// A short "stop talking" command, heard while Neo is speaking: "stop", "stop it", "Neo, be
/// quiet", "that's enough", "never mind". Longer sentences never count, so Neo's own words
/// leaking into the mic can't stop it by accident.
pub fn is_stop_command(heard: &str) -> bool {
    let t = heard.to_lowercase();
    let words: Vec<&str> = t
        .split(|c: char| !c.is_alphanumeric() && c != '\'')
        .filter(|w| !w.is_empty())
        .collect();
    if words.is_empty() || (words.len() > 5 && stop_repeats(heard) == 0) {
        return false;
    }
    const STOP: &[&str] = &[
        "stop",
        "cancel",
        "quiet",
        "enough",
        "silence",
        "hush",
        "shush",
        "nevermind",
        "abort",
    ];
    words.iter().any(|w| STOP.contains(w))
        || t.contains("shut up")
        || t.contains("never mind")
        || t.contains("be quiet")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wakes_on_the_phrase_and_common_variants() {
        for heard in [
            "Hello Neo.",
            "hello, neo!",
            "Hey Neo",
            "Hi Nio.",
            "Hello, Milo.",
            "  HELLO   NEYO  ",
        ] {
            assert_eq!(
                match_wake("hello neo", heard).as_deref(),
                Some(""),
                "{heard}"
            );
        }
    }

    #[test]
    fn keeps_the_command_after_the_phrase() {
        assert_eq!(
            match_wake("hello neo", "Hello Neo, what time is it?").as_deref(),
            Some("what time is it")
        );
        assert_eq!(
            match_wake("hello neo", "Um, hello Neo open the browser").as_deref(),
            Some("open the browser")
        );
    }

    #[test]
    fn ignores_everything_else() {
        for heard in [
            "",
            "hello",
            "Neo",
            "hello there",
            "the neon light",
            "hello new york",
        ] {
            assert_eq!(match_wake("hello neo", heard), None, "{heard}");
        }
        assert_eq!(match_wake("", "hello neo"), None);
    }

    #[test]
    fn sleep_commands() {
        for heard in [
            "Go to sleep.",
            "Goodbye, Neo!",
            "Neo, stop listening",
            "go to sleep please",
        ] {
            assert!(is_sleep_command(heard), "{heard}");
        }
        for heard in ["I need to go to sleep early tomorrow", "what time is it"] {
            assert!(!is_sleep_command(heard), "{heard}");
        }
    }

    #[test]
    fn counts_repeated_stops() {
        assert_eq!(stop_repeats("Please stop. Please stop. Please stop."), 3);
        assert_eq!(stop_repeats("stop stop stop stop"), 4);
        assert_eq!(stop_repeats("stop"), 1);
        assert_eq!(stop_repeats("stop the music"), 0);
        assert_eq!(stop_repeats("what time is it"), 0);
        assert!(is_stop_command("please stop please stop please stop"));
    }

    #[test]
    fn stop_commands_are_short_and_explicit() {
        for t in [
            "Stop.",
            "stop it",
            "Neo, stop!",
            "Be quiet",
            "That's enough",
            "never mind",
            "Shut up",
            "stop talking",
        ] {
            assert!(is_stop_command(t), "{t}");
        }
        for t in [
            "",
            "open chrome",
            "the train will stop at the next station and then we go on",
            "what's the time",
        ] {
            assert!(!is_stop_command(t), "{t}");
        }
    }
}
