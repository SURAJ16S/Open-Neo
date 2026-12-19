//! Every way of saying a task in `eval/phrasings.txt` must be understood by the rules, as the
//! right tool, with no model. `cargo test -p neo-agent --test phrasings -- --nocapture` lists misses.

use neo_agent::{Intent, parse_intent};

/// What the app would do with `said`: the tool and its arguments as text.
fn understood(said: &str) -> Vec<(String, String)> {
    match parse_intent(said) {
        Some(Intent::Tool { name, args }) => vec![(name.into(), args.to_string())],
        Some(Intent::Steps(s)) => s
            .into_iter()
            .map(|(n, a)| (n.to_string(), a.to_string()))
            .collect(),
        Some(other) => vec![(format!("{other:?}"), String::new())],
        None => vec![],
    }
}

#[test]
fn many_ways_to_say_each_task() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../eval/phrasings.txt");
    let text = std::fs::read_to_string(path).unwrap();
    let (mut tool, mut has) = ("", "");
    let (mut total, mut missed) = (0, Vec::new());
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(head) = line.strip_prefix("== ") {
            let (t, h) = head.split_once('|').unwrap_or((head, ""));
            (tool, has) = (t.trim(), h.trim());
            continue;
        }
        total += 1;
        let got = understood(line);
        let has = has.to_lowercase();
        let good = match tool {
            "none" => got.is_empty(),
            _ => got.len() == 1 && got[0].0 == tool && got[0].1.to_lowercase().contains(&has),
        };
        if !good {
            missed.push(format!("{line:<55} wanted {tool} {has}, got {got:?}"));
        }
    }
    println!("{} of {total} understood", total - missed.len());
    assert!(missed.is_empty(), "missed:\n{}", missed.join("\n"));
}

/// The guide in the app may only promise what Neo really understands.
#[test]
fn every_example_in_the_guide_works() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../ui/orb/index.html");
    let page = std::fs::read_to_string(path).unwrap();
    let data = page.split(r#"id="guide-data">"#).nth(1).unwrap();
    let data: serde_json::Value =
        serde_json::from_str(data.split("</script>").next().unwrap()).unwrap();
    let (mut total, mut missed) = (0, Vec::new());
    for section in data.as_array().unwrap() {
        for row in section["rows"].as_array().unwrap() {
            if row["ai"] == true {
                continue; // a question for the language model
            }
            let also = row["also"].as_array().unwrap();
            for say in std::iter::once(&row["say"]).chain(also) {
                total += 1;
                let got = understood(say.as_str().unwrap());
                println!("{:<32} {say:<62} {got:?}", row["do"].as_str().unwrap());
                if got.is_empty() {
                    missed.push(say.to_string());
                }
            }
        }
    }
    assert!(total > 100, "{total}");
    assert!(missed.is_empty(), "not understood: {}", missed.join(", "));
}
