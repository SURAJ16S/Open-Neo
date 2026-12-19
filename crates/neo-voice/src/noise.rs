//! Drop transcripts that aren't the user talking to Neo: coughs and breaths the recognizer
//! spells out ("Pfft.", "Hmm."), and the phrases Whisper invents on near-silence
//! ("Thank you.", "Thanks for watching!"). Real one-word answers ("yes", "stop") pass.

/// Interjections and sound words, compared after lowercasing and trimming punctuation.
const SOUNDS: &[&str] = &[
    "pfft", "pff", "pf", "psst", "hmm", "hm", "mm", "mmm", "mhm", "uh", "um", "uhm", "erm", "er",
    "ah", "aah", "oh", "ooh", "huh", "eh", "ugh", "tsk", "shh", "sh", "ha", "haha", "hehe", "heh",
    "whoa", "wow", "achoo", "cough", "sigh", "phew", "uh huh", "mm hmm", "hmm hmm",
];

/// Whisper's stock hallucinations on silence or noise (from its subtitle training data).
const PHANTOMS: &[&str] = &[
    "thank you",
    "thanks",
    "thank you very much",
    "thanks for watching",
    "thank you for watching",
    "thank you so much for watching",
    "please subscribe",
    "subscribe",
    "bye",
    "bye bye",
    "you",
    "so",
    "the end",
];

/// Words that mean nothing alone. Whisper writes "the" or "and" for a hum, a fan or far-off audio;
/// a short clip made only of these is never a command ("turn it on" has a real word in it).
const FILLER_WORDS: &[&str] = &[
    "the", "a", "an", "and", "or", "but", "of", "to", "in", "on", "at", "by", "for", "with", "as",
    "is", "it", "its", "i", "you", "he", "she", "we", "they", "that", "this", "be", "so", "if",
    "oh", "well", "like", "just", "then", "there", "here", "okay", "ok",
];

fn normalize(text: &str) -> String {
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
        .collect::<Vec<_>>()
        .join(" ")
}

/// True when `text` should be ignored rather than answered.
pub fn is_noise(text: &str) -> bool {
    let n = normalize(text);
    if n.chars().filter(|c| c.is_alphabetic()).count() < 2 {
        return true; // empty, punctuation, a lone letter or number
    }
    if SOUNDS.contains(&n.as_str()) || PHANTOMS.contains(&n.as_str()) {
        return true;
    }
    // Repeated sound words: "hmm hmm hmm", "uh uh".
    if n.split(' ').all(|w| SOUNDS.contains(&w)) {
        return true;
    }
    let words: Vec<&str> = n.split(' ').collect();
    words.len() <= 3
        && words
            .iter()
            .all(|w| FILLER_WORDS.contains(w) && *w != "okay" && *w != "ok")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drops_sounds_and_phantoms() {
        for t in [
            "Pfft.",
            "Hmm...",
            "uh",
            "Mm-hmm.",
            "(cough)",
            "...",
            "",
            "a",
            "7",
            "Thank you.",
            "Thanks for watching!",
            "you",
            "Uh, um, hmm.",
            "Bye.",
            "The",
            "the.",
            "And the",
            "it is",
        ] {
            assert!(is_noise(t), "{t:?} should be ignored");
        }
    }

    #[test]
    fn keeps_real_speech() {
        for t in [
            "Yes.",
            "No",
            "Stop.",
            "Pause",
            "Hello.",
            "Next song",
            "Thank you, Neo.",
            "Oh, open Chrome",
            "What time is it?",
            "Mute",
            "Hmm, what's this error?",
            "Okay",
            "Turn it on",
        ] {
            assert!(!is_noise(t), "{t:?} should be answered");
        }
    }
}
