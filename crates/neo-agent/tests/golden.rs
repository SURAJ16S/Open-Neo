//! Runs `eval/golden.toml` against the T0 router. Fails on any misrouted case and prints a
//! scorecard, so a rules change that steals LLM turns (or drops T0 ones) is caught in CI.

use std::time::Instant;

use neo_agent::{Intent, parse_intent};
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
struct Suite {
    case: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    say: String,
    route: String,
    tool: Option<String>,
    #[serde(default)]
    args: toml::Table,
}

fn load() -> Suite {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../eval/golden.toml");
    let text = std::fs::read_to_string(path).expect("eval/golden.toml");
    toml::from_str(&text).expect("golden.toml parses")
}

/// Every expected key must be present and equal (numbers compared as f64).
fn args_match(expected: &toml::Table, got: &Value) -> Result<(), String> {
    for (k, want) in expected {
        let want: Value = serde_json::to_value(want).unwrap();
        let have = got.get(k).cloned().unwrap_or(Value::Null);
        let same = match (want.as_f64(), have.as_f64()) {
            (Some(a), Some(b)) => (a - b).abs() < 1e-9,
            _ => want == have,
        };
        if !same {
            return Err(format!("arg `{k}`: want {want}, got {have}"));
        }
    }
    Ok(())
}

fn check(c: &Case, got: &Option<Intent>) -> Result<(), String> {
    match (c.route.as_str(), got) {
        ("llm", None) => Ok(()),
        ("llm", Some(i)) => Err(format!("should reach the LLM, but T0 took it as {i:?}")),
        ("cancel", Some(Intent::Cancel)) | ("undo", Some(Intent::Undo)) => Ok(()),
        ("t0", Some(Intent::Tool { name, args })) => {
            let want = c.tool.as_deref().ok_or("t0 case without `tool`")?;
            if *name != want {
                return Err(format!("tool: want {want}, got {name}"));
            }
            args_match(&c.args, args)
        }
        (route, got) => Err(format!("route {route}: got {got:?}")),
    }
}

#[test]
fn golden_t0_routing() {
    let suite = load();
    assert!(
        suite.case.len() >= 30,
        "suite shrank to {}",
        suite.case.len()
    );
    neo_agent::ways::warm(); // the app does this when it starts
    let mut failures = Vec::new();
    let mut worst_us = 0u128;
    for c in &suite.case {
        let t = Instant::now();
        let got = parse_intent(&c.say);
        worst_us = worst_us.max(t.elapsed().as_micros());
        if let Err(e) = check(c, &got) {
            failures.push(format!("  ✗ {:?}: {e}", c.say));
        }
    }
    let n = suite.case.len();
    println!(
        "golden T0: {}/{n} pass, slowest parse {worst_us} µs",
        n - failures.len()
    );
    assert!(
        failures.is_empty(),
        "{} golden case(s) failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
    // Plan §6.1 budget for T0 is < 20 ms; keep a wide margin.
    assert!(worst_us < 5_000, "T0 parse too slow: {worst_us} µs");
}
