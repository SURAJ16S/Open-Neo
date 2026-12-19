//! Clause splitter: speak each clause the moment it completes (master plan §5.3).
//!
//! Feed streamed tokens in; complete clauses come out. Avoids false splits on decimals
//! ("3.5"), common abbreviations ("e.g.", "Dr.") and very short fragments, which would
//! make TTS sound choppy.

const ABBREVIATIONS: &[&str] = &[
    "mr", "mrs", "ms", "dr", "prof", "sr", "jr", "st", "vs", "etc", "e.g", "i.e", "approx", "no",
    "fig",
];

#[derive(Debug, Clone)]
pub struct ClauseSplitter {
    buf: String,
    /// Commas/semicolons split only once the clause is at least this many chars,
    /// so "Yes, sir" is not chopped but long sentences start speaking early.
    soft_min: usize,
    /// Sentence enders split once at least this long ("Hi." is fine on its own).
    hard_min: usize,
}

impl Default for ClauseSplitter {
    fn default() -> Self {
        Self {
            buf: String::new(),
            soft_min: 40,
            hard_min: 2,
        }
    }
}

impl ClauseSplitter {
    pub fn new(soft_min: usize, hard_min: usize) -> Self {
        Self {
            buf: String::new(),
            soft_min,
            hard_min,
        }
    }

    /// Add streamed text; returns any clauses completed by it.
    pub fn push(&mut self, token: &str) -> Vec<String> {
        self.buf.push_str(token);
        let mut out = Vec::new();
        while let Some(end) = self.find_split() {
            let clause: String = self.buf[..end].trim().to_string();
            self.buf.drain(..end);
            if !clause.is_empty() {
                out.push(clause);
            }
        }
        out
    }

    /// End of stream: whatever is left is the last clause.
    pub fn finish(&mut self) -> Option<String> {
        let rest = std::mem::take(&mut self.buf);
        let rest = rest.trim();
        (!rest.is_empty()).then(|| rest.to_string())
    }

    /// Byte index just after a split point, if the buffer contains one.
    fn find_split(&self) -> Option<usize> {
        let b = &self.buf;
        let chars: Vec<(usize, char)> = b.char_indices().collect();
        for (pos, &(i, c)) in chars.iter().enumerate() {
            let is_hard = matches!(c, '.' | '!' | '?' | '\n' | '。' | '।');
            let is_soft = matches!(c, ',' | ';' | ':' | '—');
            if !is_hard && !is_soft {
                continue;
            }
            // Need to see the next char to know the punctuation ends a clause
            // (otherwise "3." might become "3.5"). Newline is unambiguous.
            let next = chars.get(pos + 1).map(|&(_, n)| n);
            if c != '\n' {
                match next {
                    None => return None,
                    Some(n) if !n.is_whitespace() && !matches!(n, '"' | '\'' | ')' | '”' | '’') =>
                    {
                        continue;
                    }
                    _ => {}
                }
            }
            let end = i + c.len_utf8();
            let len = b[..end].trim().chars().count();
            if c == '.' && self.is_abbreviation(&b[..i]) {
                continue;
            }
            if (is_hard && len >= self.hard_min) || (is_soft && len >= self.soft_min) {
                // Swallow closing quotes/brackets right after the punctuation.
                let mut end = end;
                for &(j, n) in &chars[pos + 1..] {
                    if matches!(n, '"' | '\'' | ')' | '”' | '’') {
                        end = j + n.len_utf8();
                    } else {
                        break;
                    }
                }
                return Some(end);
            }
        }
        None
    }

    fn is_abbreviation(&self, before_dot: &str) -> bool {
        let word = before_dot
            .rsplit(|c: char| c.is_whitespace() || c == '(')
            .next()
            .unwrap_or("");
        let w = word.to_ascii_lowercase();
        // Single capital letter initials like "J. R. R."
        if word.len() == 1 && word.chars().all(|c| c.is_ascii_uppercase()) {
            return true;
        }
        ABBREVIATIONS.contains(&w.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn split_all(tokens: &[&str]) -> Vec<String> {
        let mut s = ClauseSplitter::default();
        let mut out: Vec<String> = tokens.iter().flat_map(|t| s.push(t)).collect();
        out.extend(s.finish());
        out
    }

    #[test]
    fn splits_sentences_as_they_stream() {
        let mut s = ClauseSplitter::default();
        assert!(s.push("Hello there").is_empty());
        assert!(s.push(".").is_empty(), "must wait for the next char");
        assert_eq!(s.push(" How"), vec!["Hello there."]);
        assert!(s.push(" are you?").is_empty());
        assert_eq!(s.finish().as_deref(), Some("How are you?"));
    }

    #[test]
    fn keeps_decimals_together() {
        assert_eq!(
            split_all(&["It is 3", ".", "5 degrees", ". Nice."]),
            vec!["It is 3.5 degrees.", "Nice."]
        );
    }

    #[test]
    fn keeps_abbreviations_together() {
        assert_eq!(
            split_all(&["Ask Dr. Rao about fruit, e.g. mangoes. Then rest."]),
            vec!["Ask Dr. Rao about fruit, e.g. mangoes.", "Then rest."]
        );
    }

    #[test]
    fn soft_split_only_for_long_clauses() {
        assert_eq!(split_all(&["Yes, sir. Done."]), vec!["Yes, sir.", "Done."]);
        let long = "The meeting with the design team moved to Thursday, so your afternoon is free";
        assert_eq!(
            split_all(&[long]),
            vec![
                "The meeting with the design team moved to Thursday,",
                "so your afternoon is free"
            ]
        );
    }

    #[test]
    fn includes_closing_quote() {
        assert_eq!(
            split_all(&["He said \"go.\" Then left."]),
            vec!["He said \"go.\"", "Then left."]
        );
    }

    #[test]
    fn newline_splits_immediately() {
        let mut s = ClauseSplitter::default();
        assert_eq!(s.push("First line\n"), vec!["First line"]);
    }

    #[test]
    fn unicode_is_safe() {
        assert_eq!(split_all(&["नमस्ते। आप कैसे हैं?"]), vec!["नमस्ते।", "आप कैसे हैं?"]);
    }
}
