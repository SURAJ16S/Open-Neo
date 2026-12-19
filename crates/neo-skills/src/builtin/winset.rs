//! Windows' own switches: dark mode, the microphone, which speaker plays, night light, do not
//! disturb, energy saver, and emptying the Recycle Bin. Each one is read back after the change,
//! so Neo says it is done only when Windows agrees.

use async_trait::async_trait;
use neo_core::Tier;
use serde_json::{Value, json};

use super::{spec, winhelper::request};
use crate::{Tool, ToolCtx, ToolError, ToolOutput, ToolResult, ToolSpec, arg_str};

fn failed(s: impl Into<String>) -> ToolError {
    ToolError::Failed(s.into())
}

const SWITCHES: &[(&str, &str)] = &[
    ("dark_mode", "Dark mode"),
    ("microphone", "The microphone"),
    ("night_light", "Night light"),
    ("do_not_disturb", "Do not disturb"),
    ("energy_saver", "Energy saver"),
];

pub struct PcSwitch(ToolSpec);
impl PcSwitch {
    pub fn new() -> Self {
        let mut s = spec(
            "pc.switch",
            Tier::Reversible,
            "Turn a Windows setting on or off: dark_mode, microphone (off = muted), night_light, do_not_disturb or energy_saver (battery saver).",
            json!({
                "type": "object",
                "properties": {
                    "what": {"enum": ["dark_mode", "microphone", "night_light", "do_not_disturb", "energy_saver"]},
                    "state": {"enum": ["on", "off"]}
                },
                "required": ["what", "state"]
            }),
            &[
                "turn on dark mode",
                "mute my microphone",
                "turn on night light",
                "turn on do not disturb",
                "turn on battery saver",
            ],
        );
        (s.undoable, s.timeout_ms) = (true, 45_000);
        Self(s)
    }
}

async fn flip(what: &str, state: &str) -> ToolResult<Value> {
    request(json!({"cmd": "switch", "what": what, "state": state})).await
}

#[async_trait]
impl Tool for PcSwitch {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn call(&self, args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        let (what, state) = (arg_str(&args, "what")?, arg_str(&args, "state")?);
        let name = SWITCHES
            .iter()
            .find(|s| s.0 == what)
            .ok_or_else(|| ToolError::InvalidArgs(format!("unknown setting `{what}`")))?
            .1;
        if ctx.dry_run {
            return Ok(ToolOutput::text(format!("Would turn {what} {state}.")));
        }
        let v = flip(what, state).await?;
        if v["state"] != state {
            return Err(failed(format!(
                "{name} didn't change; Windows still has it {}",
                v["state"].as_str().unwrap_or("as it was")
            )));
        }
        let same = v["before"] == v["state"];
        let already = if same { "already " } else { "" };
        let summary = match (what, state) {
            ("microphone", "off") => format!(
                "The microphone is {already}muted, so I can't hear you either. To turn it back on, type it to me or use your keyboard's microphone key."
            ),
            _ => format!("{name} is {already}{state}."),
        };
        Ok(ToolOutput {
            summary,
            undo: (!same).then(|| json!({"what": what, "state": v["before"]})),
            data: v,
            ..ToolOutput::text("")
        })
    }
    async fn undo(&self, r: &Value, _: &ToolCtx) -> ToolResult<()> {
        flip(
            r["what"].as_str().unwrap_or(""),
            r["state"].as_str().unwrap_or(""),
        )
        .await
        .map(|_| ())
    }
}

pub struct SoundOutput(ToolSpec);
impl SoundOutput {
    pub fn new() -> Self {
        let mut s = spec(
            "sound.output",
            Tier::Reversible,
            "Choose which speaker, headphones or screen plays the sound. Without `device`, say which ones there are.",
            json!({
                "type": "object",
                "properties": {"device": {"type": "string", "description": "words from its name, e.g. headphones"}}
            }),
            &[
                "switch the sound to my headphones",
                "play sound through the speakers",
                "what sound devices do I have",
            ],
        );
        s.undoable = true;
        Self(s)
    }
}

/// The device meant by `want`, out of their names.
fn matching(names: &[String], want: &str) -> Result<usize, String> {
    const GROUPS: [&[&str]; 3] = [
        &[
            "headphone",
            "headset",
            "earphone",
            "earbud",
            "airpod",
            "bud",
        ],
        &["speaker"],
        &["tv", "monitor", "hdmi", "display", "screen"],
    ];
    let want = want.to_lowercase();
    let words: Vec<&str> = want
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| {
            !matches!(
                *w,
                "" | "my" | "the" | "laptop" | "pc" | "computer" | "bluetooth"
            )
        })
        .map(|w| w.strip_suffix('s').unwrap_or(w))
        .collect();
    let has = |n: &str, w: &str| {
        let n = n.to_lowercase();
        n.contains(w)
            || GROUPS
                .iter()
                .any(|g| g.contains(&w) && g.iter().any(|x| n.contains(x)))
    };
    let hits: Vec<usize> = (0..names.len())
        .filter(|i| !words.is_empty() && words.iter().all(|w| has(&names[*i], w)))
        .collect();
    match hits.as_slice() {
        [one] => Ok(*one),
        [] => Err(format!(
            "I don't see that one. Connected now: {}",
            names.join(", ")
        )),
        many => {
            let m: Vec<&str> = many.iter().map(|i| names[*i].as_str()).collect();
            Err(format!("which one: {}?", m.join(", or ")))
        }
    }
}

#[async_trait]
impl Tool for SoundOutput {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn call(&self, args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        let want = args["device"].as_str().unwrap_or("").trim();
        if ctx.dry_run {
            return Ok(ToolOutput::text(format!("Would play sound on {want}.")));
        }
        let v = request(json!({"cmd": "sound_output"})).await?;
        let col = |k: &str| -> Vec<String> {
            let of = |d: &Value| d[k].as_str().unwrap_or("").to_string();
            v["devices"]
                .as_array()
                .into_iter()
                .flatten()
                .map(of)
                .collect()
        };
        let (names, ids) = (col("name"), col("id"));
        let now = ids.iter().position(|i| v["current"] == i.as_str());
        let now_name = now.map_or("nothing", |i| names[i].as_str()).to_string();
        if names.is_empty() {
            return Err(failed("Windows has no speaker or headphones connected"));
        }
        if want.is_empty() {
            let rest: Vec<&str> = (0..names.len())
                .filter(|i| Some(*i) != now)
                .map(|i| names[i].as_str())
                .collect();
            let also = match rest.is_empty() {
                true => "It's the only one connected.".to_string(),
                false => format!("Also connected: {}.", rest.join(", ")),
            };
            return Ok(ToolOutput {
                summary: format!("Sound plays on {now_name}. {also}"),
                data: v,
                ..ToolOutput::text("")
            });
        }
        let i = matching(&names, want).map_err(failed)?;
        if Some(i) == now {
            return Ok(ToolOutput::text(format!(
                "Sound already plays on {now_name}."
            )));
        }
        let after = request(json!({"cmd": "sound_output", "device": ids[i]})).await?;
        if after["current"] != ids[i].as_str() {
            return Err(failed(format!("Windows kept the sound on {now_name}")));
        }
        Ok(ToolOutput {
            summary: format!("Sound now plays on {}.", names[i]),
            undo: now.map(|n| json!({ "id": ids[n] })),
            data: after,
            ..ToolOutput::text("")
        })
    }
    async fn undo(&self, r: &Value, _: &ToolCtx) -> ToolResult<()> {
        request(json!({"cmd": "sound_output", "device": r["id"]}))
            .await
            .map(|_| ())
    }
}

pub struct RecycleEmpty(ToolSpec);
impl RecycleEmpty {
    pub fn new() -> Self {
        let mut s = spec(
            "recycle.empty",
            Tier::Destructive,
            "Empty the Recycle Bin: deletes everything in it for good. Always asks the user first.",
            json!({"type": "object", "properties": {}}),
            &["empty the recycle bin", "empty the trash"],
        );
        s.timeout_ms = 120_000;
        Self(s)
    }
}

#[async_trait]
impl Tool for RecycleEmpty {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn prepare(&self, _: Value, ctx: &ToolCtx) -> ToolResult<Value> {
        if ctx.dry_run {
            return Ok(json!({}));
        }
        let v = request(json!({"cmd": "recycle_bin"})).await?;
        if v["items"] == 0 {
            return Err(failed("the Recycle Bin is already empty"));
        }
        Ok(json!({ "items": v["items"], "mb": v["mb"] }))
    }
    fn ask(&self, a: &Value) -> Option<String> {
        Some(format!(
            "Delete everything in the Recycle Bin for good\n{} items, {} MB. This can't be undone",
            a["items"], a["mb"]
        ))
    }
    async fn call(&self, args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        if ctx.dry_run {
            return Ok(ToolOutput::text("Would empty the Recycle Bin."));
        }
        let v = request(json!({"cmd": "recycle_bin", "action": "empty"})).await?;
        if v["items"] != 0 {
            return Err(failed(format!(
                "{} items are still in the Recycle Bin; something may be using them",
                v["items"]
            )));
        }
        Ok(ToolOutput::text(format!(
            "The Recycle Bin is empty. That freed {} MB.",
            args["mb"]
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn devices_by_what_people_call_them() {
        let n: Vec<String> = [
            "Speakers (Realtek(R) Audio)",
            "Headset (WH-1000XM4)",
            "LG TV (NVIDIA High Definition Audio)",
        ]
        .map(String::from)
        .into();
        for (said, i) in [
            ("my headphones", 1),
            ("the laptop speakers", 0),
            ("the monitor", 2),
            ("wh-1000xm4", 1),
            ("LG", 2),
        ] {
            assert_eq!(matching(&n, said), Ok(i), "{said}");
        }
        assert!(matching(&n, "kitchen").unwrap_err().contains("Realtek"));
        assert!(matching(&n, "audio").unwrap_err().starts_with("which one"));
        assert!(matching(&n, "my").is_err());
    }

    /// Sets each thing to what it already is: nothing changes.
    /// `cargo test -p neo-skills live_same -- --ignored --nocapture`
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn live_same() {
        for what in ["dark_mode", "microphone", "do_not_disturb", "night_light"] {
            let v = request(json!({"cmd": "switch", "what": what}))
                .await
                .unwrap();
            let w = flip(what, v["state"].as_str().unwrap()).await.unwrap();
            println!("{what}: {v} -> {w}");
            assert_eq!(v["state"], w["state"]);
        }
        let v = request(json!({"cmd": "sound_output"})).await.unwrap();
        println!("{v}");
        let w = request(json!({"cmd": "sound_output", "device": v["current"]})).await;
        assert_eq!(w.unwrap()["current"], v["current"]);
        println!("{}", request(json!({"cmd": "recycle_bin"})).await.unwrap());
    }
}
