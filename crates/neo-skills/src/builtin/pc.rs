//! PC control: media, volume, windows, lock/power, system status, clipboard.
//! Everything goes through the shared Windows helper (`winhelper`). Tiers follow the master
//! plan: reading is Tier 0; volume/media/window moves are Tier 1 (reversible, logged);
//! closing a window and shutting down are Tier 3 (confirm every time).

use async_trait::async_trait;
use neo_core::Tier;
use serde_json::{Value, json};

use super::{spec, winhelper::request};
use crate::{Tool, ToolCtx, ToolError, ToolOutput, ToolResult, ToolSpec, arg_str};

fn s(v: &Value, k: &str) -> String {
    v[k].as_str().unwrap_or_default().to_string()
}

/// "Sirra by Guru Randhawa" from a media session answer.
fn track(v: &Value) -> Option<String> {
    let (title, artist) = (s(v, "title"), s(v, "artist"));
    match (title.is_empty(), artist.is_empty()) {
        (true, _) => None,
        (false, true) => Some(title),
        (false, false) => Some(format!("{title} by {artist}")),
    }
}

// ---------------------------------------------------------------- media

pub struct MediaControl(ToolSpec);
impl MediaControl {
    pub fn new() -> Self {
        Self(spec(
            "media.control",
            Tier::Reversible,
            "Control music or video playing on the PC (Spotify, YouTube in a browser, etc.): \
             play, pause, toggle, next track, previous track, stop.",
            json!({"type": "object", "properties": {
                "action": {"enum": ["play", "pause", "toggle", "next", "previous", "stop"]}
            }, "required": ["action"]}),
            &[
                "pause the music",
                "next song",
                "play",
                "skip this track",
                "go back a song",
                "resume",
            ],
        ))
    }
}

#[async_trait]
impl Tool for MediaControl {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn call(&self, args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        let action = arg_str(&args, "action")?.to_string();
        if ctx.dry_run {
            return Ok(ToolOutput::text(format!(
                "Would send {action} to the media player."
            )));
        }
        let v = request(json!({"cmd": "media", "action": action})).await?;
        let paused = s(&v, "status") == "Paused";
        let summary = match (action.as_str(), track(&v)) {
            ("next", Some(t)) => format!("Skipped to {t}."),
            ("next", None) => "Skipped to the next track.".into(),
            ("previous", Some(t)) => format!("Back to {t}."),
            ("previous", None) => "Back to the previous track.".into(),
            ("stop", _) => "Stopped.".into(),
            ("pause", _) => "Paused.".into(),
            ("toggle", _) if paused => "Paused.".into(),
            (_, Some(t)) => format!("Playing {t}."),
            _ => "Playing.".into(),
        };
        Ok(ToolOutput {
            summary,
            data: v,
            ..ToolOutput::text("")
        })
    }
}

pub struct MediaNow(ToolSpec);
impl MediaNow {
    pub fn new() -> Self {
        Self(spec(
            "media.now",
            Tier::Benign,
            "Say what song or video is playing on the PC right now.",
            json!({"type": "object", "properties": {}}),
            &["what's playing", "what song is this", "who sings this"],
        ))
    }
}

#[async_trait]
impl Tool for MediaNow {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn call(&self, _: Value, _: &ToolCtx) -> ToolResult<ToolOutput> {
        let v = request(json!({"cmd": "media", "action": "now"})).await?;
        let summary = match track(&v) {
            Some(t) if s(&v, "status") == "Playing" => format!("Playing: {t}."),
            Some(t) => format!("{t} ({}).", s(&v, "status").to_lowercase()),
            None => "Nothing is playing.".into(),
        };
        Ok(ToolOutput {
            summary,
            data: v,
            untrusted: true, // track titles are someone else's text
            undo: None,
        })
    }
}

// ---------------------------------------------------------------- brightness

pub struct BrightnessSet(ToolSpec);
impl BrightnessSet {
    pub fn new() -> Self {
        let mut sp = spec(
            "brightness.set",
            Tier::Reversible,
            "Change the screen brightness of the built-in display: set to a percent (0-100) or \
             turn it up or down by a step (default 10).",
            json!({"type": "object", "properties": {
                "action": {"enum": ["set", "up", "down"]},
                "value": {"type": "integer", "minimum": 0, "maximum": 100}
            }, "required": ["action"]}),
            &[
                "brightness 40",
                "dim the screen",
                "brighter",
                "reduce the brightness",
            ],
        );
        sp.undoable = true;
        Self(sp)
    }
}

#[async_trait]
impl Tool for BrightnessSet {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn call(&self, args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        let action = arg_str(&args, "action")?.to_string();
        if action == "set" && args["value"].as_i64().is_none() {
            return Err(ToolError::InvalidArgs(
                "set needs a value from 0 to 100".into(),
            ));
        }
        if ctx.dry_run {
            return Ok(ToolOutput::text(format!(
                "Would change the brightness ({action})."
            )));
        }
        let mut req = json!({"cmd": "brightness", "action": action});
        if let Some(v) = args["value"].as_i64() {
            req["value"] = v.into();
        }
        let v = request(req).await?;
        Ok(ToolOutput {
            summary: format!("Brightness {}%.", v["level"]),
            data: v.clone(),
            untrusted: false,
            undo: Some(json!({"level": v["before"]})),
        })
    }
    async fn undo(&self, receipt: &Value, _: &ToolCtx) -> ToolResult<()> {
        request(json!({"cmd": "brightness", "action": "set", "value": receipt["level"]})).await?;
        Ok(())
    }
}

pub struct BrightnessGet(ToolSpec);
impl BrightnessGet {
    pub fn new() -> Self {
        Self(spec(
            "brightness.get",
            Tier::Benign,
            "Read the current screen brightness (percent) of the built-in display.",
            json!({"type": "object", "properties": {}}),
            &["what's the brightness"],
        ))
    }
}

#[async_trait]
impl Tool for BrightnessGet {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn call(&self, _args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        if ctx.dry_run {
            return Ok(ToolOutput::text("Would read the brightness."));
        }
        let v = request(json!({"cmd": "brightness", "action": "get"})).await?;
        Ok(ToolOutput::text(format!("Brightness is {}%.", v["level"])))
    }
}

// ---------------------------------------------------------------- volume

pub struct VolumeSet(ToolSpec);
impl VolumeSet {
    pub fn new() -> Self {
        let mut sp = spec(
            "volume.set",
            Tier::Reversible,
            "Change the PC's speaker volume: set to a percent (0-100), turn up or down by a \
             step (default 10), mute or unmute.",
            json!({"type": "object", "properties": {
                "action": {"enum": ["set", "up", "down", "mute", "unmute"]},
                "value": {"type": "integer", "minimum": 0, "maximum": 100}
            }, "required": ["action"]}),
            &[
                "volume 30",
                "turn it up",
                "louder",
                "quieter",
                "mute",
                "unmute the sound",
            ],
        );
        sp.undoable = true;
        Self(sp)
    }
}

#[async_trait]
impl Tool for VolumeSet {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn call(&self, args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        let action = arg_str(&args, "action")?.to_string();
        if action == "set" && args["value"].as_i64().is_none() {
            return Err(ToolError::InvalidArgs(
                "set needs a value from 0 to 100".into(),
            ));
        }
        if ctx.dry_run {
            return Ok(ToolOutput::text(format!(
                "Would change the volume ({action})."
            )));
        }
        let mut req = json!({"cmd": "volume", "action": action});
        if let Some(v) = args["value"].as_i64() {
            req["value"] = v.into();
        }
        let before = request(json!({"cmd": "volume", "action": "get"})).await?;
        let v = request(req).await?;
        let summary = if v["muted"] == true {
            "Muted.".to_string()
        } else {
            format!("Volume {}%.", v["level"])
        };
        Ok(ToolOutput {
            summary,
            data: v.clone(),
            untrusted: false,
            undo: Some(json!({"level": before["level"], "muted": before["muted"]})),
        })
    }
    async fn undo(&self, receipt: &Value, _: &ToolCtx) -> ToolResult<()> {
        request(json!({"cmd": "volume", "action": "set", "value": receipt["level"]})).await?;
        if receipt["muted"] == true {
            request(json!({"cmd": "volume", "action": "mute"})).await?;
        }
        Ok(())
    }
}

pub struct VolumeGet(ToolSpec);
impl VolumeGet {
    pub fn new() -> Self {
        Self(spec(
            "volume.get",
            Tier::Benign,
            "Read the PC's current speaker volume (sound level) and whether it is muted. \
             Always use this to answer how loud or what the volume is; never guess it.",
            json!({"type": "object", "properties": {}}),
            &[
                "what's the volume",
                "what is the sound level",
                "how loud is it",
                "what volume is it at",
                "is it muted",
            ],
        ))
    }
}

#[async_trait]
impl Tool for VolumeGet {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn call(&self, _: Value, _: &ToolCtx) -> ToolResult<ToolOutput> {
        let v = request(json!({"cmd": "volume", "action": "get"})).await?;
        let summary = if v["muted"] == true {
            format!("The sound is muted (volume is at {}%).", v["level"])
        } else {
            format!("The volume is {}%.", v["level"])
        };
        Ok(ToolOutput {
            summary,
            data: v,
            ..ToolOutput::text("")
        })
    }
}

// ---------------------------------------------------------------- windows

pub struct WindowControl(ToolSpec);
impl WindowControl {
    pub fn new() -> Self {
        Self(spec(
            "window.control",
            Tier::Reversible,
            "Arrange windows: focus (switch to) an open app or window, minimize, maximize or \
             restore it (bring it back), go to the next window, minimize_others (all but this one), \
             minimize_all, restore_all, or show the desktop. `target` is an app name or \
             part of a window title; leave it out for the window in front.",
            json!({"type": "object", "properties": {
                "action": {"enum": ["focus", "minimize", "maximize", "restore", "next", "minimize_others", "minimize_all", "restore_all", "show_desktop"]},
                "target": {"type": "string"}
            }, "required": ["action"]}),
            &[
                "switch to chrome",
                "go to VS Code",
                "minimize this",
                "maximize the window",
                "bring the window back",
                "switch window",
                "minimize everything",
                "show desktop",
            ],
        ))
    }
}

#[async_trait]
impl Tool for WindowControl {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn call(&self, args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        let action = arg_str(&args, "action")?.to_string();
        let target = args["target"].as_str().unwrap_or("").trim().to_string();
        if action == "focus" && target.is_empty() {
            return Err(ToolError::InvalidArgs("which app or window?".into()));
        }
        if ctx.dry_run {
            return Ok(ToolOutput::text(format!("Would {action} {target}.")));
        }
        let v = request(json!({"cmd": "window", "action": action, "target": target})).await?;
        let name = if s(&v, "title").is_empty() {
            target
        } else {
            s(&v, "title")
        };
        let summary = match action.as_str() {
            "minimize" | "maximize" | "restore" if v["already"] == true => {
                format!("{name} is already {}.", s(&v, "state"))
            }
            "next" => format!("Switched to {name}."),
            "minimize_others" => format!("Minimized everything except {name}."),
            "restore_all" => "Brought all the windows back.".into(),
            "focus" => format!("Switched to {name}."),
            "minimize" => format!("Minimized {name}."),
            "maximize" => format!("Maximized {name}."),
            "restore" => format!("Restored {name}."),
            "minimize_all" => "Minimized all windows.".into(),
            _ => "Showing the desktop.".into(),
        };
        Ok(ToolOutput {
            summary,
            data: v,
            ..ToolOutput::text("")
        })
    }
}

pub struct WindowClose(ToolSpec);
impl WindowClose {
    pub fn new() -> Self {
        Self(spec(
            "window.close",
            // Closing can lose unsaved work or running jobs, so it asks every time.
            Tier::Destructive,
            "Close an open window or app. `target` is an app name or part of a window title; \
             leave it out for the window in front. The app may still ask to save.",
            json!({"type": "object", "properties": {"target": {"type": "string"}}}),
            &["close this window", "close chrome", "quit spotify"],
        ))
    }
}

#[async_trait]
impl Tool for WindowClose {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn call(&self, args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        let target = args["target"].as_str().unwrap_or("").trim().to_string();
        if ctx.dry_run {
            return Ok(ToolOutput::text(format!("Would close {target}.")));
        }
        let v = request(json!({"cmd": "window", "action": "close", "target": target})).await?;
        // Say "closed" only if the window is really gone.
        let title = s(&v, "title");
        let summary = if v["done"] == true {
            format!("Closed {title}.")
        } else {
            format!(
                "I asked {title} to close, but it's still open. It may be asking whether to save \
                 something, or it ignores close requests."
            )
        };
        Ok(ToolOutput {
            summary,
            data: v,
            ..ToolOutput::text("")
        })
    }
}

pub struct WindowList(ToolSpec);
impl WindowList {
    pub fn new() -> Self {
        Self(spec(
            "window.list",
            Tier::Benign,
            "List the open windows and apps, front to back.",
            json!({"type": "object", "properties": {}}),
            &[
                "what windows are open",
                "which apps are running",
                "what do I have open",
            ],
        ))
    }
}

#[async_trait]
impl Tool for WindowList {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn call(&self, _: Value, _: &ToolCtx) -> ToolResult<ToolOutput> {
        let v = request(json!({"cmd": "window", "action": "list"})).await?;
        let list: Vec<String> = v["windows"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|w| format!("{} ({})", s(w, "title"), s(w, "app")))
            .collect();
        Ok(ToolOutput {
            summary: format!("{} windows open: {}", list.len(), list.join("; ")),
            data: v,
            untrusted: true, // window titles show web pages, emails, chats
            undo: None,
        })
    }
}

// ---------------------------------------------------------------- system

pub struct SystemLock(ToolSpec);
impl SystemLock {
    pub fn new() -> Self {
        Self(spec(
            "system.lock",
            Tier::Reversible,
            "Lock the PC (back to the sign-in screen; everything stays open).",
            json!({"type": "object", "properties": {}}),
            &["lock the pc", "lock my computer", "lock the screen"],
        ))
    }
}

#[async_trait]
impl Tool for SystemLock {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn call(&self, _: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        if !ctx.dry_run {
            run("rundll32.exe", &["user32.dll,LockWorkStation"]).await?;
        }
        Ok(ToolOutput::text("Locking the PC."))
    }
}

pub struct SystemPower(ToolSpec);
impl SystemPower {
    pub fn new() -> Self {
        Self(spec(
            "system.power",
            Tier::Destructive,
            "Shut down, restart or sleep the PC, or cancel a pending shutdown/restart. \
             Shutdown and restart wait 60 seconds so they can be cancelled.",
            json!({"type": "object", "properties": {
                "action": {"enum": ["shutdown", "restart", "sleep", "cancel"]}
            }, "required": ["action"]}),
            &[
                "shut down the computer",
                "restart the pc",
                "put the pc to sleep",
                "cancel the shutdown",
            ],
        ))
    }
}

#[async_trait]
impl Tool for SystemPower {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn call(&self, args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        let action = arg_str(&args, "action")?;
        let msg = "Neo: shutting down in 60 seconds. Say 'cancel the shutdown' to stop it.";
        let (prog, argv, summary): (&str, Vec<&str>, &str) = match action {
            "shutdown" => (
                "shutdown.exe",
                vec!["/s", "/t", "60", "/c", msg],
                "Shutting down in 60 seconds. Say 'cancel the shutdown' to stop it.",
            ),
            "restart" => (
                "shutdown.exe",
                vec!["/r", "/t", "60", "/c", msg],
                "Restarting in 60 seconds. Say 'cancel the shutdown' to stop it.",
            ),
            "cancel" => ("shutdown.exe", vec!["/a"], "Cancelled the shutdown."),
            _ => (
                "rundll32.exe",
                vec!["powrprof.dll,SetSuspendState", "0,1,0"],
                "Going to sleep.",
            ),
        };
        if !ctx.dry_run {
            run(prog, &argv).await?;
        }
        Ok(ToolOutput::text(summary))
    }
}

async fn run(prog: &str, args: &[&str]) -> ToolResult<()> {
    let st = tokio::process::Command::new(prog)
        .args(args)
        .status()
        .await
        .map_err(|e| ToolError::Failed(format!("{prog}: {e}")))?;
    if st.success() {
        Ok(())
    } else {
        Err(ToolError::Failed(format!("{prog} exited with {st}")))
    }
}

pub struct SystemStatus(ToolSpec);
impl SystemStatus {
    pub fn new() -> Self {
        Self(spec(
            "system.status",
            Tier::Benign,
            "Check the PC: battery level and charging, CPU and memory use, the apps using the \
             most CPU or memory, and the speaker volume.",
            json!({"type": "object", "properties": {
                "about": {"enum": ["memory", "cpu"], "description": "which apps use the most of it"}
            }}),
            &[
                "battery level",
                "how much battery is left",
                "what's using my cpu",
                "why is my pc slow",
                "how much memory is free",
                "what's the volume",
            ],
        ))
    }
}

#[async_trait]
impl Tool for SystemStatus {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn call(&self, args: Value, _: &ToolCtx) -> ToolResult<ToolOutput> {
        let mut v = request(json!({"cmd": "status"})).await?;
        if let Some(about) = args["about"].as_str() {
            let (key, field, unit, used) = match about {
                "memory" => ("top_memory", "mb", " MB", "memory_used_percent"),
                _ => ("top_cpu", "cpu_percent", "%", "cpu_percent"),
            };
            let apps: Vec<String> = v[key]
                .as_array()
                .into_iter()
                .flatten()
                .take(3)
                .map(|t| format!("{} with {}{unit}", s(t, "app"), t[field]))
                .collect();
            let name = if about == "memory" {
                "Memory"
            } else {
                "The processor"
            };
            return Ok(ToolOutput {
                summary: format!("{name} is {}% used. Most: {}.", v[used], apps.join(", ")),
                data: v,
                ..ToolOutput::text("")
            });
        }
        if let Ok(vol) = request(json!({"cmd": "volume", "action": "get"})).await {
            v["volume_percent"] = vol["level"].clone();
            v["muted"] = vol["muted"].clone();
        }
        let battery = match v["battery_percent"].as_i64() {
            Some(b) if v["plugged_in"] == true => format!("Battery {b}% (plugged in)"),
            Some(b) => format!("Battery {b}%"),
            None => "No battery".into(),
        };
        let top = v["top_cpu"]
            .as_array()
            .and_then(|a| a.first())
            .map(|t| format!(", busiest app {} ({}%)", s(t, "app"), t["cpu_percent"]))
            .unwrap_or_default();
        let vol = match (v["muted"] == true, v["volume_percent"].as_i64()) {
            (true, _) => ", sound muted".to_string(),
            (false, Some(p)) => format!(", volume {p}%"),
            _ => String::new(),
        };
        Ok(ToolOutput {
            summary: format!(
                "{battery}, CPU {}%, memory {}% used{top}{vol}.",
                v["cpu_percent"], v["memory_used_percent"]
            ),
            data: v,
            ..ToolOutput::text("")
        })
    }
}

pub struct ClipboardRead(ToolSpec);
impl ClipboardRead {
    pub fn new() -> Self {
        Self(spec(
            "clipboard.read",
            Tier::Benign,
            "Read the text the user copied (the clipboard), e.g. to summarize, explain or \
             translate it.",
            json!({"type": "object", "properties": {}}),
            &[
                "read what I copied",
                "summarize the clipboard",
                "explain what I just copied",
            ],
        ))
    }
}

#[async_trait]
impl Tool for ClipboardRead {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn call(&self, _: Value, _: &ToolCtx) -> ToolResult<ToolOutput> {
        let v = request(json!({"cmd": "clipboard"})).await?;
        let text = s(&v, "text");
        if text.trim().is_empty() {
            return Err(ToolError::Failed("there's no text on the clipboard".into()));
        }
        Ok(ToolOutput {
            summary: format!(
                "The clipboard has {} characters of text.",
                text.chars().count()
            ),
            data: json!({ "text": text }),
            untrusted: true,
            undo: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registry() -> crate::Registry {
        super::super::registry()
    }

    #[test]
    fn tiers_match_the_risk() {
        let r = registry();
        let tier = |n: &str| r.specs().into_iter().find(|s| s.name == n).unwrap().tier;
        for n in [
            "media.now",
            "window.list",
            "system.status",
            "clipboard.read",
        ] {
            assert_eq!(tier(n), Tier::Benign, "{n}");
        }
        for n in [
            "media.control",
            "volume.set",
            "window.control",
            "system.lock",
        ] {
            assert_eq!(tier(n), Tier::Reversible, "{n}");
        }
        for n in ["window.close", "system.power"] {
            assert_eq!(tier(n), Tier::Destructive, "{n}");
        }
    }

    #[test]
    fn requests_find_the_right_tool() {
        let r = registry();
        for (q, tool) in [
            ("pause the music", "media.control"),
            ("next song", "media.control"),
            ("what song is playing", "media.now"),
            ("turn the volume up", "volume.set"),
            ("what is the sound level", "volume.get"),
            ("switch to chrome", "window.control"),
            ("minimize everything", "window.control"),
            ("close this window", "window.close"),
            ("lock my computer", "system.lock"),
            ("shut down the pc", "system.power"),
            ("how much battery do I have", "system.status"),
            ("what's using my cpu", "system.status"),
            ("summarize what I copied", "clipboard.read"),
        ] {
            let got: Vec<_> = r.retrieve(q, 5).iter().map(|s| s.name.clone()).collect();
            assert!(got.iter().any(|n| n == tool), "{q}: {got:?}");
        }
    }

    #[test]
    fn track_names() {
        assert_eq!(
            track(&json!({"title": "Sirra", "artist": "Guru"})).unwrap(),
            "Sirra by Guru"
        );
        assert_eq!(
            track(&json!({"title": "Clip", "artist": ""})).unwrap(),
            "Clip"
        );
        assert!(track(&json!({})).is_none());
    }

    /// Talks to the real PC (read-only): `cargo test -p neo-skills pc -- --ignored --nocapture`
    #[cfg(windows)]
    #[tokio::test]
    #[ignore]
    async fn reads_the_real_pc() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = ToolCtx {
            data_dir: dir.path().into(),
            fs_read_roots: vec![],
            dry_run: false,
        };
        for t in [
            Box::new(SystemStatus::new()) as Box<dyn Tool>,
            Box::new(MediaNow::new()),
            Box::new(WindowList::new()),
        ] {
            let st = std::time::Instant::now();
            let out = t.call(json!({}), &ctx).await.unwrap();
            eprintln!(
                "{} ({} ms): {}",
                t.spec().name,
                st.elapsed().as_millis(),
                out.summary
            );
        }
    }

    /// Opens the Camera app, then closes it and checks it is really gone:
    /// `cargo test -p neo-skills closes_the_camera -- --ignored --nocapture`
    #[cfg(windows)]
    #[tokio::test]
    #[ignore]
    async fn closes_the_camera_app() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = ToolCtx {
            data_dir: dir.path().into(),
            fs_read_roots: vec![],
            dry_run: false,
        };
        super::super::system::AppsOpen::new()
            .call(json!({"name": "camera"}), &ctx)
            .await
            .unwrap();
        tokio::time::sleep(std::time::Duration::from_secs(4)).await;
        let before = WindowList::new()
            .call(json!({}), &ctx)
            .await
            .unwrap()
            .summary;
        eprintln!("before: {before}");
        let out = WindowClose::new()
            .call(json!({"target": "camera"}), &ctx)
            .await
            .unwrap();
        eprintln!("close: {} {}", out.summary, out.data);
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        let after = WindowList::new()
            .call(json!({}), &ctx)
            .await
            .unwrap()
            .summary;
        eprintln!("after: {after}");
        assert!(
            before.to_lowercase().contains("camera"),
            "camera never opened"
        );
        assert!(
            !after.to_lowercase().contains("camera"),
            "camera still open"
        );
        assert!(out.summary.starts_with("Closed"));
    }

    /// Reads the brightness, lowers it by 10, then puts it back.
    /// `cargo test -p neo-skills live_brightness -- --ignored --nocapture`
    #[tokio::test]
    #[ignore]
    async fn live_brightness() {
        let a = request(json!({"cmd":"brightness","action":"get"}))
            .await
            .unwrap();
        let b = request(json!({"cmd":"brightness","action":"down","value":10}))
            .await
            .unwrap();
        println!("before {} -> after {}", a["level"], b["level"]);
        let c = request(json!({"cmd":"brightness","action":"set","value":a["level"]}))
            .await
            .unwrap();
        println!("restored {}", c["level"]);
        assert_eq!(c["level"], a["level"]);
        assert!(b["level"].as_i64() < a["level"].as_i64() || a["level"].as_i64() < Some(10));
    }
}
