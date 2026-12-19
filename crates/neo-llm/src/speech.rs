//! Speech-friendly text (master plan §6.3, §26): no markdown, URLs or code read aloud.
//! The UI still shows the rich text; this is only what goes to TTS.

pub fn to_speakable(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_code_block = false;
    for line in text.lines() {
        let t = line.trim_start();
        if t.starts_with("```") {
            if !in_code_block {
                push_sentence(&mut out, "I've put the code on screen.");
            }
            in_code_block = !in_code_block;
            continue;
        }
        if in_code_block {
            continue;
        }
        let t = t.trim_start_matches('#').trim_start();
        let t = strip_list_marker(t);
        let cleaned = clean_inline(t);
        if !cleaned.trim().is_empty() {
            push_sentence(&mut out, cleaned.trim());
        }
    }
    out
}

fn push_sentence(out: &mut String, s: &str) {
    if !out.is_empty() {
        out.push(' ');
    }
    out.push_str(s);
}

fn strip_list_marker(t: &str) -> &str {
    if let Some(rest) = t
        .strip_prefix("- ")
        .or_else(|| t.strip_prefix("* "))
        .or_else(|| t.strip_prefix("• "))
    {
        return rest;
    }
    let digits = t.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits > 0 && t[digits..].starts_with(". ") {
        return &t[digits + 2..];
    }
    t
}

/// Pictures the voice would read out by name or stumble over.
fn is_emoji(c: char) -> bool {
    matches!(c as u32, 0x1F000..=0x1FAFF | 0x2600..=0x27BF | 0xFE0F | 0x200D)
}

fn clean_inline(t: &str) -> String {
    let mut s = String::with_capacity(t.len());
    let mut words = Vec::new();
    for word in t.split_whitespace() {
        let w = word.trim_matches(|c| matches!(c, '(' | ')' | '<' | '>'));
        if w.starts_with("http://") || w.starts_with("https://") || w.starts_with("www.") {
            words.push("the link on screen".to_string());
        } else {
            words.push(word.to_string());
        }
    }
    let joined = words.join(" ");
    // [label](url) -> label
    let mut chars = joined.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '*' | '_' | '`' => {}
            c if is_emoji(c) => {}
            '[' => {
                let label: String = chars.by_ref().take_while(|&c| c != ']').collect();
                s.push_str(&label);
                if chars.peek() == Some(&'(') {
                    for c in chars.by_ref() {
                        if c == ')' {
                            break;
                        }
                    }
                }
            }
            _ => s.push(c),
        }
    }
    s.replace(" & ", " and ")
        .replace('%', " percent")
        .replace("  ", " ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_markdown() {
        assert_eq!(
            to_speakable("## Weather\n- **Sunny**, 31%"),
            "Weather Sunny, 31 percent"
        );
    }

    #[test]
    fn drops_emoji() {
        assert_eq!(to_speakable("Nice one! \u{1F60F}").trim(), "Nice one!");
        assert_eq!(to_speakable("\u{1F3B5}"), "");
    }

    #[test]
    fn replaces_urls_and_links() {
        assert_eq!(
            to_speakable("See https://example.com/x for more"),
            "See the link on screen for more"
        );
        assert_eq!(
            to_speakable("Read [the docs](https://x.y) now"),
            "Read the docs now"
        );
    }

    #[test]
    fn hides_code_blocks() {
        assert_eq!(
            to_speakable("Try this:\n```rust\nfn main() {}\n```\nDone."),
            "Try this: I've put the code on screen. Done."
        );
    }

    #[test]
    fn numbered_lists() {
        assert_eq!(to_speakable("1. Eggs\n2. Milk"), "Eggs Milk");
    }

    #[test]
    fn plain_text_untouched() {
        assert_eq!(to_speakable("It's 6 pm, Boss."), "It's 6 pm, Boss.");
    }
}
