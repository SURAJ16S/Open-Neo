//! User settings in `<data_dir>/settings.json`, edited from the Settings page. Only the keys
//! below are accepted, each validated, so the page can't write arbitrary data.

use std::path::Path;

use anyhow::{Result, bail};
use serde_json::{Value, json};

/// Kokoro voices Neo offers: (id, label). British voices speak en-gb.
pub const VOICES: &[(&str, &str)] = &[
    ("bm_fable", "Fable (British man)"),
    ("bm_george", "George (British man)"),
    ("bm_lewis", "Lewis (British man)"),
    ("bm_daniel", "Daniel (British man)"),
    ("bf_emma", "Emma (British woman)"),
    ("bf_isabella", "Isabella (British woman)"),
    ("bf_alice", "Alice (British woman)"),
    ("bf_lily", "Lily (British woman)"),
    ("am_adam", "Adam (American man)"),
    ("am_michael", "Michael (American man)"),
    ("af_heart", "Heart (American woman)"),
    ("af_bella", "Bella (American woman)"),
    ("af_sarah", "Sarah (American woman)"),
];

pub const EFFECTS: &[(&str, &str)] = &[
    ("jarvis", "Jarvis (metallic, like an AI butler)"),
    ("clear", "Clear (light polish)"),
    ("warm", "Warm"),
    ("off", "Natural (plain voice, no effects)"),
];

/// Shortcuts offered for stopping Neo from any app: (id, label). The first is the default.
pub const STOP_KEYS: &[(&str, &str)] = &[
    ("ctrl+alt+q", "Ctrl + Alt + Q"),
    ("ctrl+alt+backspace", "Ctrl + Alt + Backspace"),
    ("ctrl+shift+f12", "Ctrl + Shift + F12"),
    ("pause", "Pause key"),
    ("off", "Off"),
];

/// The stop shortcut chosen in Settings.
pub fn stop_key(data_dir: &Path) -> String {
    raw(data_dir)
        .get("stop_key")
        .and_then(Value::as_str)
        .filter(|k| STOP_KEYS.iter().any(|(id, _)| id == k))
        .unwrap_or(STOP_KEYS[0].0)
        .to_string()
}

/// The settings the page shows, with defaults filled in.
pub fn read(data_dir: &Path) -> Value {
    let vs = crate::VoiceSettings::load(data_dir);
    let raw = raw(data_dir);
    json!({
        "voice": vs.voice,
        "voice_fx": vs.voice_fx,
        "voice_speed": (f64::from(vs.voice_speed) * 100.0).round() / 100.0,
        "wake_enabled": raw.get("wake_enabled").and_then(Value::as_bool).unwrap_or(true),
        "wake_phrase": raw.get("wake_phrase").and_then(Value::as_str).unwrap_or("hello neo"),
        "interrupt": raw.get("interrupt").and_then(Value::as_bool).unwrap_or(false),
        "quit_on_close": quit_on_close(data_dir),
        "stop_key": stop_key(data_dir),
        "stop_keys": STOP_KEYS.iter().map(|(id, l)| json!({"id": id, "label": l})).collect::<Vec<_>>(),
        "sounds": raw.get("sounds").and_then(Value::as_bool).unwrap_or(true),
        "chatter": chatter_level(data_dir),
        "remember_chats": neo_skills::conversations::enabled(data_dir),
        "live_screen": raw.get("live_screen").and_then(Value::as_bool).unwrap_or(false),
        "live_camera": raw.get("live_camera").and_then(Value::as_bool).unwrap_or(false),
        "permissions": neo_skills::permissions::list(data_dir),
        "voices": VOICES.iter().map(|(id, l)| json!({"id": id, "label": l})).collect::<Vec<_>>(),
        "effects": EFFECTS.iter().map(|(id, l)| json!({"id": id, "label": l})).collect::<Vec<_>>(),
    })
}

/// Whether closing the window quits Neo (default: no, it keeps listening from the tray).
pub fn quit_on_close(data_dir: &Path) -> bool {
    raw(data_dir)
        .get("quit_on_close")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

fn raw(data_dir: &Path) -> Value {
    std::fs::read_to_string(data_dir.join("settings.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}))
}

/// Validate one setting. Returns the value to store.
pub fn check(key: &str, v: &Value) -> Result<Value> {
    Ok(match key {
        "voice" => {
            let s = v.as_str().unwrap_or_default();
            if !VOICES.iter().any(|(id, _)| *id == s) {
                bail!("unknown voice `{s}`");
            }
            json!(s)
        }
        "voice_fx" => {
            let s = v.as_str().unwrap_or_default();
            if !EFFECTS.iter().any(|(id, _)| *id == s) {
                bail!("unknown voice effect `{s}`");
            }
            json!(s)
        }
        "voice_speed" => {
            let x = v.as_f64().unwrap_or(f64::NAN);
            if !(0.5..=2.0).contains(&x) {
                bail!("speed must be between 0.5 and 2.0");
            }
            json!((x * 100.0).round() / 100.0)
        }
        "wake_phrase" => {
            let s = v.as_str().unwrap_or_default().trim().to_lowercase();
            if s.is_empty() || s.len() > 40 || !s.chars().all(|c| c.is_alphabetic() || c == ' ') {
                bail!("the wake phrase should be 1-40 letters, like “hello neo”");
            }
            json!(s)
        }
        "stop_key" => {
            let s = v.as_str().unwrap_or_default();
            if !STOP_KEYS.iter().any(|(id, _)| *id == s) {
                bail!("unknown shortcut `{s}`");
            }
            json!(s)
        }
        "chatter" => match v.as_str() {
            Some(l @ ("off" | "rare" | "normal" | "often")) => json!(l),
            _ => bail!("chatter must be off, rare, normal or often"),
        },
        "wake_enabled" | "interrupt" | "quit_on_close" | "live_screen" | "live_camera"
        | "sounds" | "remember_chats" => match v.as_bool() {
            Some(b) => json!(b),
            None => bail!("{key} must be on or off"),
        },
        _ => bail!("unknown setting `{key}`"),
    })
}

/// How chatty Neo is when it has been quiet: off, rare, normal (default) or often.
pub fn chatter_level(data_dir: &Path) -> String {
    raw(data_dir)
        .get("chatter")
        .and_then(Value::as_str)
        .filter(|l| ["off", "rare", "normal", "often"].contains(l))
        .unwrap_or("normal")
        .to_string()
}

/// Sound effects on? (default yes)
pub fn sounds_on(data_dir: &Path) -> bool {
    raw(data_dir)
        .get("sounds")
        .and_then(Value::as_bool)
        .unwrap_or(true)
}

/// Save one setting (atomically, keeping every other key in the file).
pub fn set(data_dir: &Path, key: &str, value: &Value) -> Result<()> {
    let value = check(key, value)?;
    let mut all = raw(data_dir);
    all[key] = value;
    std::fs::create_dir_all(data_dir)?;
    let path = data_dir.join("settings.json");
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(&all)?)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_valid_keeps_others_and_rejects_junk() {
        let d = std::env::temp_dir().join(format!("neo-settings-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("settings.json"), r#"{"actions_enabled": true}"#).unwrap();

        set(&d, "voice", &json!("bf_emma")).unwrap();
        set(&d, "voice_speed", &json!(1.1)).unwrap();
        set(&d, "wake_phrase", &json!("  Hey Jarvis ")).unwrap();
        set(&d, "interrupt", &json!(true)).unwrap();
        assert_eq!(stop_key(&d), "ctrl+alt+q");
        set(&d, "stop_key", &json!("pause")).unwrap();
        let r = read(&d);
        assert_eq!(r["stop_key"], "pause");
        assert_eq!(r["voice"], "bf_emma");
        assert_eq!(r["voice_speed"], 1.1);
        assert_eq!(r["wake_phrase"], "hey jarvis");
        assert_eq!(r["interrupt"], true);
        let raw = std::fs::read_to_string(d.join("settings.json")).unwrap();
        assert!(raw.contains("actions_enabled"), "other keys survive: {raw}");

        for (k, v) in [
            ("voice", json!("../../etc")),
            ("voice_fx", json!("evil")),
            ("voice_speed", json!(9)),
            ("wake_phrase", json!("")),
            ("wake_phrase", json!("rm -rf")),
            ("interrupt", json!("yes")),
            ("stop_key", json!("a")),
            ("actions_enabled", json!(true)), // only the Actions switch may set this
        ] {
            assert!(set(&d, k, &v).is_err(), "{k}={v}");
        }
        let _ = std::fs::remove_dir_all(&d);
    }
}
