//! Catch Neo hearing itself. The mic picks up the speaker; when the transcript is just words
//! Neo said a moment ago ("...say hello Neo when you need me"), it must not wake or command
//! Neo. Compared on words, so Whisper's punctuation and capitalisation don't matter.

fn words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '\'' {
                c
            } else {
                ' '
            }
        })
        .collect::<String>()
        .split_whitespace()
        .map(str::to_string)
        .collect()
}

/// True when `heard` (2+ words) is a phrase Neo just said, or (3+ words) mostly made of
/// words Neo just said. A lone "yes" or "stop" is never treated as an echo.
pub fn is_echo(heard: &str, said: &[String]) -> bool {
    let h = words(heard);
    if h.len() < 2 {
        return false;
    }
    let hj = format!(" {} ", h.join(" "));
    let mut vocab = std::collections::HashSet::new();
    for s in said {
        let w = words(s);
        if format!(" {} ", w.join(" ")).contains(&hj) {
            return true;
        }
        vocab.extend(w);
    }
    h.len() >= 3 && h.iter().filter(|w| vocab.contains(*w)).count() * 5 >= h.len() * 4
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(s: &[&str]) -> Vec<String> {
        s.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn hears_its_own_sleep_line() {
        let s = said(&["Going to sleep. Say hello Neo when you need me."]);
        assert!(is_echo("Hello, Neo.", &s)); // would wake it
        assert!(is_echo("say hello neo when you need me", &s));
        assert!(is_echo("Going to sleep, say hello Neo when you", &s));
    }

    #[test]
    fn real_speech_is_not_an_echo() {
        let s = said(&["The speaker volume is 46%.", "Battery is at 100%."]);
        assert!(!is_echo("Pause", &s));
        assert!(!is_echo("Yes", &s));
        assert!(!is_echo("open the camera", &s));
        assert!(!is_echo("what's playing right now", &s));
        assert!(!is_echo("volume 30", &said(&[])));
    }
}
