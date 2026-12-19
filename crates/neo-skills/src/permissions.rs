//! What the user lets Neo do without asking, set on the Settings page (not by popups).
//!
//! Each capability group is **Allow** (just do it), **Ask** (confirmation card every time) or
//! **Block** (never). Saved in `settings.json` under `permissions` and read on every decision, so
//! a change on the Settings page applies instantly. Limits that no setting can lift:
//! - Shutdown/restart and moving files can only be Ask or Block, never Allow.
//! - Content read from the screen or camera is untrusted: while a turn is acting on it, Allow
//!   is treated as Ask, so text on a web page can't talk Neo into using the camera.
//! - The Actions switch still comes first: with Actions off nothing above tier 0 runs.

use std::path::Path;

use serde_json::{Value, json};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Allow,
    Ask,
    Block,
}

impl Mode {
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Allow => "allow",
            Mode::Ask => "ask",
            Mode::Block => "block",
        }
    }
    fn parse(s: &str) -> Option<Self> {
        match s {
            "allow" => Some(Mode::Allow),
            "ask" => Some(Mode::Ask),
            "block" => Some(Mode::Block),
            _ => None,
        }
    }
}

pub struct Group {
    pub id: &'static str,
    pub label: &'static str,
    pub detail: &'static str,
    pub modes: &'static [Mode],
    pub default: Mode,
}

const ALL: &[Mode] = &[Mode::Allow, Mode::Ask, Mode::Block];
const NO_ALLOW: &[Mode] = &[Mode::Ask, Mode::Block];

pub const GROUPS: &[Group] = &[
    Group {
        id: "camera",
        label: "Camera",
        detail: "Take photos and look through the webcam (the camera light turns on briefly)",
        modes: ALL,
        default: Mode::Allow,
    },
    Group {
        id: "screen",
        label: "Screen",
        detail: "Read the screen, take screenshots, and describe what's on it",
        modes: ALL,
        default: Mode::Allow,
    },
    Group {
        id: "display",
        label: "Sound, screen and quick settings",
        detail: "Volume, which speaker plays, microphone mute, brightness, dark mode, night light, do not disturb and energy saver (all easy to undo)",
        modes: ALL,
        default: Mode::Allow,
    },
    Group {
        id: "control",
        label: "Type, press keys and click",
        detail: "Type text, press shortcuts and click buttons in other apps for you. Never types into password fields. Ask shows what will be typed and where",
        modes: ALL,
        default: Mode::Ask,
    },
    Group {
        id: "apps",
        label: "Open apps, websites and files",
        detail: "Launch programs and websites, and open files you name",
        modes: ALL,
        default: Mode::Allow,
    },
    Group {
        id: "memory",
        label: "Notes, lists, reminders, alarms and memory",
        detail: "Save notes and lists, set reminders, timers and alarms, and remember facts about you (stored only on this PC)",
        modes: ALL,
        default: Mode::Allow,
    },
    Group {
        id: "windows",
        label: "Windows, media and lock",
        detail: "Switch, minimise, snap and scroll windows, play or pause media, lock the PC",
        modes: ALL,
        default: Mode::Allow,
    },
    Group {
        id: "clipboard",
        label: "Clipboard",
        detail: "Read what you copied and put text on the clipboard",
        modes: ALL,
        default: Mode::Allow,
    },
    Group {
        id: "network",
        label: "Wi-Fi and Bluetooth",
        detail: "Turn Wi-Fi or Bluetooth on or off. Switching Wi-Fi off ends the internet connection until it is back on",
        modes: ALL,
        default: Mode::Ask,
    },
    Group {
        id: "web",
        label: "Web search, weather and exchange rates",
        detail: "Look things up online. Only the search words, city or page address leave this PC; nothing else about you",
        modes: ALL,
        default: Mode::Allow,
    },
    Group {
        id: "close",
        label: "Close apps and windows",
        detail: "Close a window when you ask (the app may still ask to save)",
        modes: ALL,
        default: Mode::Ask,
    },
    Group {
        id: "power",
        label: "Shut down, restart, sleep",
        detail: "Always waits 60 seconds so you can cancel; can't be set to Allow",
        modes: NO_ALLOW,
        default: Mode::Ask,
    },
    Group {
        id: "files",
        label: "Read, create, copy and zip files",
        detail: "Read documents to summarise them, and make new files, folders, copies and zips in Documents, Downloads and Desktop. Never overwrites; nothing leaves this PC",
        modes: ALL,
        default: Mode::Allow,
    },
    Group {
        id: "move",
        label: "Move, rename or delete files",
        detail: "Delete means the Recycle Bin, and all three can be undone. Emptying the Recycle Bin can't. Can't be set to Allow",
        modes: NO_ALLOW,
        default: Mode::Ask,
    },
];

fn group(id: &str) -> Option<&'static Group> {
    GROUPS.iter().find(|g| g.id == id)
}

/// Which group (if any) governs this call of `tool`.
pub fn group_of(tool: &str, args: &Value) -> Option<&'static Group> {
    let id = match tool {
        "camera.capture" => "camera",
        "vision.look" => match args["source"].as_str().unwrap_or("camera") {
            "screen" | "window" => "screen",
            _ => "camera",
        },
        "screen.read" | "screen.capture" => "screen",
        "volume.set" | "brightness.set" | "pc.switch" | "sound.output" => "display",
        "input.type" | "input.erase" | "input.keys" | "ui.click" | "app.type" | "screen.click"
        | "nav.go" | "text.edit" | "input.dictate" | "input.save_as" => "control",
        "apps.open" | "web.open" | "files.open" | "files.search" => "apps",
        "notes.add" | "memory.remember" | "reminder.add" | "reminder.cancel" | "timer.set"
        | "alarm.set" | "alarm.cancel" | "list.change" => "memory",
        "window.arrange" | "window.control" | "input.scroll" | "media.control" | "system.lock" => {
            "windows"
        }
        "clipboard.read" | "clipboard.write" => "clipboard",
        "radio.set" => "network",
        "weather.get" | "web.search" | "web.read" | "convert.currency" => "web",
        "window.close" => "close",
        "system.power" => "power",
        "files.create" | "files.copy" | "files.zip" | "files.unzip" | "doc.read" => "files",
        "files.move" | "files.rename" | "files.delete" | "recycle.empty" => "move",
        _ => return None,
    };
    group(id)
}

fn raw(data_dir: &Path) -> Value {
    std::fs::read_to_string(data_dir.join("settings.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .unwrap_or_else(|| json!({}))
}

/// The user's choice for a group (the default if unset or not allowed for that group).
pub fn mode_of(data_dir: &Path, g: &Group) -> Mode {
    raw(data_dir)["permissions"][g.id]
        .as_str()
        .and_then(Mode::parse)
        .filter(|m| g.modes.contains(m))
        .unwrap_or(g.default)
}

/// The mode governing this call, if the tool is governed at all.
pub fn mode_for(data_dir: &Path, tool: &str, args: &Value) -> Option<(&'static Group, Mode)> {
    group_of(tool, args).map(|g| (g, mode_of(data_dir, g)))
}

/// Save one group's choice (atomically, keeping every other setting).
pub fn set(data_dir: &Path, id: &str, mode: &str) -> Result<(), String> {
    let g = group(id).ok_or_else(|| format!("unknown permission `{id}`"))?;
    let m = Mode::parse(mode)
        .filter(|m| g.modes.contains(m))
        .ok_or_else(|| format!("{} can't be set to `{mode}`", g.label))?;
    let mut all = raw(data_dir);
    if !all.is_object() {
        all = json!({});
    }
    if !all["permissions"].is_object() {
        all["permissions"] = json!({});
    }
    all["permissions"][id] = json!(m.as_str());
    std::fs::create_dir_all(data_dir).map_err(|e| e.to_string())?;
    let path = data_dir.join("settings.json");
    let tmp = path.with_extension("json.tmp");
    std::fs::write(
        &tmp,
        serde_json::to_vec_pretty(&all).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

/// For the Settings page.
pub fn list(data_dir: &Path) -> Value {
    json!(
        GROUPS
            .iter()
            .map(|g| json!({
                "id": g.id,
                "label": g.label,
                "detail": g.detail,
                "mode": mode_of(data_dir, g).as_str(),
                "modes": g.modes.iter().map(|m| m.as_str()).collect::<Vec<_>>(),
            }))
            .collect::<Vec<_>>()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_set_validate_and_keep_other_settings() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(
            d.path().join("settings.json"),
            r#"{"actions_enabled": true}"#,
        )
        .unwrap();
        let cam = group("camera").unwrap();
        assert_eq!(mode_of(d.path(), cam), Mode::Allow);
        assert_eq!(mode_of(d.path(), group("power").unwrap()), Mode::Ask);

        set(d.path(), "camera", "block").unwrap();
        set(d.path(), "close", "allow").unwrap();
        assert_eq!(mode_of(d.path(), cam), Mode::Block);
        assert_eq!(mode_of(d.path(), group("close").unwrap()), Mode::Allow);
        assert!(
            std::fs::read_to_string(d.path().join("settings.json"))
                .unwrap()
                .contains("actions_enabled")
        );

        // Shutdown and file moves can never be Allow, and junk is rejected.
        assert!(set(d.path(), "power", "allow").is_err());
        assert!(set(d.path(), "move", "allow").is_err());
        assert!(set(d.path(), "camera", "yes").is_err());
        assert!(set(d.path(), "nope", "ask").is_err());
        // A hand-edited settings file can't sneak Allow in either.
        std::fs::write(
            d.path().join("settings.json"),
            r#"{"permissions":{"power":"allow"}}"#,
        )
        .unwrap();
        assert_eq!(mode_of(d.path(), group("power").unwrap()), Mode::Ask);
    }

    #[test]
    fn vision_look_follows_its_source() {
        assert_eq!(group_of("vision.look", &json!({})).unwrap().id, "camera");
        assert_eq!(
            group_of("vision.look", &json!({"source": "camera"}))
                .unwrap()
                .id,
            "camera"
        );
        assert_eq!(
            group_of("vision.look", &json!({"source": "screen"}))
                .unwrap()
                .id,
            "screen"
        );
        assert_eq!(
            group_of("vision.look", &json!({"source": "window"}))
                .unwrap()
                .id,
            "screen"
        );
        assert!(group_of("time.now", &json!({})).is_none());
    }
}

#[cfg(test)]
mod coverage {
    /// Every tool that can ever ask (anything above Benign) must belong to a Settings category,
    /// so a card never appears for something the user cannot configure.
    #[test]
    fn every_asking_tool_has_a_setting() {
        let r = crate::builtin::registry();
        let mut missing = Vec::new();
        for s in r.specs() {
            if s.tier == neo_core::Tier::Benign {
                continue;
            }
            // vision.look depends on its source; the others do not need arguments.
            let g = super::group_of(&s.name, &serde_json::json!({"source": "screen"}));
            if g.is_none() {
                missing.push(s.name.clone());
            }
        }
        assert!(missing.is_empty(), "no Settings category for: {missing:?}");
    }

    #[test]
    fn every_group_can_be_reached_by_a_tool() {
        let r = crate::builtin::registry();
        for g in super::GROUPS {
            let used = r.specs().any(|s| {
                ["camera", "screen"]
                    .iter()
                    .map(|src| super::group_of(&s.name, &serde_json::json!({"source": src})))
                    .any(|x| x.is_some_and(|x| x.id == g.id))
            });
            assert!(used, "group {} governs no tool", g.id);
        }
    }
}
