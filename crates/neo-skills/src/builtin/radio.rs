//! Wi-Fi and Bluetooth on/off, through the Windows radio API (no administrator rights needed).
//! The state is read back after a change, so Neo only says it switched when Windows agrees.
//! Turning Wi-Fi off ends the internet connection (web search and weather stop until it is back
//! on); Neo itself keeps working because the language model runs on this PC.

use async_trait::async_trait;
use neo_core::Tier;
use serde_json::{Value, json};

use super::{spec, winhelper::request};
use crate::{Tool, ToolCtx, ToolError, ToolOutput, ToolResult, ToolSpec, arg_str};

fn device(args: &Value) -> ToolResult<String> {
    match arg_str(args, "device")?
        .to_lowercase()
        .replace(['-', ' '], "")
        .as_str()
    {
        "wifi" | "wireless" | "wlan" => Ok("wifi".into()),
        "bluetooth" | "bt" => Ok("bluetooth".into()),
        other => Err(ToolError::InvalidArgs(format!(
            "device must be wifi or bluetooth, not '{other}'"
        ))),
    }
}

fn pretty(d: &str) -> &'static str {
    if d == "wifi" { "Wi-Fi" } else { "Bluetooth" }
}

fn state_line(v: &Value) -> String {
    let d = pretty(v["device"].as_str().unwrap_or("wifi"));
    let on = v["state"] == "on";
    let mut s = format!("{d} is {}", if on { "on" } else { "off" });
    if let Some(n) = v["ssid"].as_str().filter(|n| !n.is_empty()) {
        s.push_str(&format!(", connected to {n}"));
    } else if on && v["device"] == "wifi" {
        match v["connected"].as_bool() {
            Some(true) => s.push_str(" and connected to a network"),
            Some(false) => s.push_str(", not connected to a network"),
            None => {}
        }
    }
    s.push('.');
    s
}

pub struct RadioSet(ToolSpec);
impl RadioSet {
    pub fn new() -> Self {
        let mut sp = spec(
            "radio.set",
            Tier::Reversible,
            "Turn Wi-Fi or Bluetooth on or off. Turning Wi-Fi off disconnects the internet, so \
             web search and weather stop working until it is turned back on.",
            json!({"type": "object", "properties": {
                "device": {"enum": ["wifi", "bluetooth"]},
                "state": {"enum": ["on", "off"]}
            }, "required": ["device", "state"]}),
            &[
                "turn on bluetooth",
                "turn off wifi",
                "disable bluetooth",
                "enable wifi",
                "switch off the wifi",
            ],
        );
        sp.undoable = true;
        sp.timeout_ms = 45_000;
        Self(sp)
    }
}

#[async_trait]
impl Tool for RadioSet {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn call(&self, args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        let dev = device(&args)?;
        let state = arg_str(&args, "state")?.to_lowercase();
        if state != "on" && state != "off" {
            return Err(ToolError::InvalidArgs("state must be on or off".into()));
        }
        if ctx.dry_run {
            return Ok(ToolOutput::text(format!(
                "Would turn {} {state}.",
                pretty(&dev)
            )));
        }
        let v = request(json!({"cmd": "radio", "action": "set", "device": dev, "state": state}))
            .await?;
        let summary = if v["before"] == v["state"] {
            format!("Already done. {}", state_line(&v))
        } else {
            state_line(&v)
        };
        if v["state"] != state.as_str() {
            return Err(ToolError::Failed(format!(
                "I asked Windows to turn {} {state}, but it still reports {}",
                pretty(&dev),
                v["state"]
            )));
        }
        Ok(ToolOutput {
            summary,
            data: v.clone(),
            untrusted: false,
            undo: Some(json!({"device": dev, "state": v["before"]})),
        })
    }
    async fn undo(&self, receipt: &Value, _: &ToolCtx) -> ToolResult<()> {
        request(json!({"cmd": "radio", "action": "set", "device": receipt["device"], "state": receipt["state"]})).await?;
        Ok(())
    }
}

pub struct RadioGet(ToolSpec);
impl RadioGet {
    pub fn new() -> Self {
        let mut sp = spec(
            "radio.get",
            Tier::Benign,
            "Check whether Wi-Fi or Bluetooth is on (and which Wi-Fi network is connected).",
            json!({"type": "object", "properties": {
                "device": {"enum": ["wifi", "bluetooth"]}
            }, "required": ["device"]}),
            &[
                "is bluetooth on",
                "is the wifi on",
                "which wifi am I connected to",
                "bluetooth status",
            ],
        );
        sp.timeout_ms = 45_000;
        Self(sp)
    }
}

#[async_trait]
impl Tool for RadioGet {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn call(&self, args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        let dev = device(&args)?;
        if ctx.dry_run {
            return Ok(ToolOutput::text(format!("Would check {}.", pretty(&dev))));
        }
        let v = request(json!({"cmd": "radio", "action": "get", "device": dev})).await?;
        Ok(ToolOutput {
            summary: state_line(&v),
            data: v,
            // The network name is text the network owner chose.
            untrusted: true,
            undo: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_names_are_forgiving() {
        for (i, o) in [
            ("Wi-Fi", "wifi"),
            ("wifi", "wifi"),
            ("Wi Fi", "wifi"),
            ("Bluetooth", "bluetooth"),
            ("BT", "bluetooth"),
        ] {
            assert_eq!(device(&json!({"device": i})).unwrap(), o);
        }
        assert!(device(&json!({"device": "nfc"})).is_err());
    }

    #[test]
    fn state_reads_naturally() {
        let v = json!({"device": "wifi", "state": "on", "ssid": "HomeNet"});
        assert_eq!(state_line(&v), "Wi-Fi is on, connected to HomeNet.");
        assert_eq!(
            state_line(&json!({"device": "bluetooth", "state": "off"})),
            "Bluetooth is off."
        );
        assert_eq!(
            state_line(&json!({"device": "wifi", "state": "on", "connected": false})),
            "Wi-Fi is on, not connected to a network."
        );
        assert_eq!(
            state_line(&json!({"device": "wifi", "state": "on", "connected": true})),
            "Wi-Fi is on and connected to a network."
        );
        assert_eq!(
            state_line(&json!({"device": "wifi", "state": "on"})),
            "Wi-Fi is on."
        );
    }

    #[test]
    fn registered_with_the_right_tiers() {
        let r = super::super::registry();
        assert_eq!(r.get("radio.set").unwrap().spec().tier, Tier::Reversible);
        assert_eq!(r.get("radio.get").unwrap().spec().tier, Tier::Benign);
    }

    /// Reads both radios, then "sets" each to the state it is already in (no change happens).
    /// `cargo test -p neo-skills live_radio -- --ignored --nocapture`
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn live_radio() {
        let ctx = ToolCtx {
            data_dir: std::env::temp_dir(),
            fs_read_roots: vec![],
            dry_run: false,
        };
        for dev in ["wifi", "bluetooth"] {
            let got = RadioGet::new().call(json!({"device": dev}), &ctx).await;
            let out = match got {
                Ok(o) => o,
                Err(e) => {
                    println!("{dev}: {e}");
                    continue;
                }
            };
            println!("{dev}: {}", out.summary);
            let state = out.data["state"].as_str().unwrap().to_string();
            let same = RadioSet::new()
                .call(json!({"device": dev, "state": state}), &ctx)
                .await
                .unwrap();
            println!("{dev} set to its current state: {}", same.summary);
            assert!(same.summary.starts_with("Already done"), "{}", same.summary);
            assert_eq!(same.data["state"], out.data["state"]);
        }
    }
}
