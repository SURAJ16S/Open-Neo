//! Launching apps (MVP story 4). Windows first; other OSes get their shim later (neo-platform).

use async_trait::async_trait;
use neo_core::Tier;
use serde_json::{Value, json};

use super::{spec, winhelper::request};
use crate::{Tool, ToolCtx, ToolError, ToolOutput, ToolResult, ToolSpec, arg_str};

/// Spoken name → launch target understood by Windows `start`.
const ALIASES: &[(&[&str], &str, &str)] = &[
    (&["chrome", "google chrome", "browser"], "chrome", "Chrome"),
    (
        &["vs code", "vscode", "visual studio code", "code"],
        "code",
        "VS Code",
    ),
    (&["spotify", "music"], "spotify:", "Spotify"),
    (&["notepad"], "notepad", "Notepad"),
    (&["calculator", "calc"], "calc", "Calculator"),
    (
        &["explorer", "file explorer", "files"],
        "explorer",
        "File Explorer",
    ),
    (
        &["terminal", "windows terminal", "cmd", "command prompt"],
        "wt",
        "Terminal",
    ),
    (&["settings"], "ms-settings:", "Settings"),
    (&["edge", "microsoft edge"], "msedge", "Edge"),
    (&["cursor"], "cursor", "Cursor"),
    (
        &["camera", "webcam", "the camera"],
        "microsoft.windows.camera:",
        "Camera",
    ),
    (&["task manager"], "taskmgr", "Task Manager"),
    (&["paint", "ms paint"], "mspaint", "Paint"),
    (
        &["snipping tool", "screenshot tool"],
        "ms-screenclip:",
        "Snipping Tool",
    ),
    (&["photos"], "ms-photos:", "Photos"),
    (&["clock", "alarms"], "ms-clock:", "Clock"),
    (&["control panel"], "control", "Control Panel"),
];

/// Resolve a spoken app name to `(launch target, display name)`.
pub fn resolve_app(name: &str) -> Option<(&'static str, &'static str)> {
    let n = name.trim().to_lowercase();
    let n = n.trim_end_matches(".exe");
    ALIASES
        .iter()
        .find(|(names, _, _)| names.contains(&n))
        .map(|(_, target, display)| (*target, *display))
}

pub struct AppsOpen(ToolSpec);
impl AppsOpen {
    pub fn new() -> Self {
        let known: Vec<&str> = ALIASES.iter().map(|(_, _, d)| *d).collect();
        let mut sp = spec(
            "apps.open",
            Tier::Reversible,
            &format!(
                "Open an app by name: any installed app works (well known: {}). If it is already open it \
                 comes to the front; set new to true for another window. For websites use web_open.",
                known.join(", ")
            ),
            json!({"type": "object", "properties": {"name": {"type": "string", "minLength": 1}, "new": {"type": "boolean", "description": "open another window even if one is open"}}, "required": ["name"]}),
            &[
                "open chrome",
                "launch vs code",
                "start spotify",
                "open a new terminal",
            ],
        );
        sp.timeout_ms = 25_000;
        Self(sp)
    }
}

#[async_trait]
impl Tool for AppsOpen {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn call(&self, args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        let name = arg_str(&args, "name")?;
        let new = args["new"] == true;
        // Only allow-listed apps or ones Windows lists on the Start menu: an arbitrary string here
        // would be a command-execution hole.
        let Some((target, display)) = resolve_app(name) else {
            return open_installed(name, new, ctx).await;
        };
        if !ctx.dry_run {
            let prep = request(json!({"cmd": "open_prep", "name": display, "new": new})).await;
            if prep.as_ref().is_ok_and(|v| v["open"] == true) {
                return Ok(ToolOutput::text(format!(
                    "{display} was open; I brought it to the front."
                )));
            }
            launch(target).await?;
            // Wait for the window, so a next step ("... and type hello") lands in it.
            if prep.is_ok() && !target.starts_with("ms-screenclip") {
                let seen = request(json!({"cmd": "open_wait", "name": display})).await;
                if seen.is_ok_and(|v| v["seen"] == false) {
                    return Ok(ToolOutput::text(format!(
                        "I started {display}, but its window hasn't appeared yet."
                    )));
                }
            }
        }
        let mut note = String::new();
        if display == "Camera" && super::winperm::privacy_allowed("webcam") == Some(false) {
            if !ctx.dry_run {
                let _ = launch(super::winperm::settings_page("webcam")).await;
            }
            note = " But camera access is turned off in Windows, so it will show no picture. \
                    I opened the Camera privacy page: turn on Camera access and Let apps access \
                    your camera."
                .into();
        }
        Ok(ToolOutput::text(format!("Opening {display}.{note}")))
    }
}

/// Any other app installed on this PC, found on the Start menu and opened by its Windows id.
async fn open_installed(name: &str, new: bool, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
    let not_found = || {
        ToolError::Failed(format!(
            "I can't find an app called {name} on this PC. If it's a website, say its address"
        ))
    };
    if name.len() > 60 || name.chars().any(|c| "\\/&|<>^\"'`$;%".contains(c)) {
        return Err(not_found());
    }
    if ctx.dry_run {
        return Ok(ToolOutput::text(format!("Would open {name}.")));
    }
    let app = request(json!({"cmd": "find_app", "name": name}))
        .await
        .map_err(|_| not_found())?;
    let (id, title) = (
        app["id"].as_str().unwrap_or_default().to_string(),
        app["name"].as_str().unwrap_or(name).to_string(),
    );
    let prep = request(json!({"cmd": "open_prep", "name": title, "new": new})).await?;
    if prep["open"] == true {
        return Ok(ToolOutput::text(format!(
            "{title} was open; I brought it to the front."
        )));
    }
    start_detached("explorer.exe", &[&format!("shell:AppsFolder\\{id}")]).await?;
    let seen = request(json!({"cmd": "open_wait", "name": title})).await?;
    Ok(ToolOutput::text(if seen["seen"] == true {
        format!("Opened {title}.")
    } else {
        format!("I started {title}, but its window hasn't appeared yet.")
    }))
}

/// CREATE_BREAKAWAY_FROM_JOB: an opened app belongs to the user, not to Neo, and must survive Neo
/// quitting (Neo's child processes are ended with it, see neo_audio::os::kill_children_on_exit).
const BREAKAWAY: u32 = 0x0100_0000;

/// Start a program with exact arguments (no shell in between), so it outlives Neo.
pub(crate) async fn start_detached(program: &str, args: &[&str]) -> ToolResult<()> {
    let start = |flags: u32| {
        let mut c = tokio::process::Command::new(program);
        c.args(args);
        #[cfg(windows)]
        c.creation_flags(flags);
        let _ = flags;
        c.spawn()
    };
    start(BREAKAWAY)
        // Whoever started Neo may not allow its programs to leave the group ("Access is denied").
        // The browser or Explorer that does the opening is not ours, so plain starting works too.
        .or_else(|_| start(0))
        .map(|_| ())
        .map_err(|e| ToolError::Failed(format!("couldn't start {program}: {e}")))
}

/// Hand a target to the OS shell (`start` on Windows).
pub(crate) async fn launch(target: &str) -> ToolResult<()> {
    #[cfg(windows)]
    let start = |flags: u32| {
        let mut c = tokio::process::Command::new("cmd");
        c.args(["/C", "start", "", target]);
        c.creation_flags(flags);
        c.spawn()
    };
    #[cfg(windows)]
    let status = match start(BREAKAWAY).or_else(|_| start(0)) {
        Ok(mut child) => child.wait().await,
        Err(e) => Err(e),
    };
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = tokio::process::Command::new("open");
        c.arg(target);
        c
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut cmd = {
        let mut c = tokio::process::Command::new("xdg-open");
        c.arg(target);
        c
    };
    #[cfg(not(windows))]
    let status = cmd.status().await;
    let status =
        status.map_err(|e| ToolError::Failed(format!("couldn't launch `{target}`: {e}")))?;
    if status.success() {
        Ok(())
    } else {
        Err(ToolError::Failed(format!(
            "`{target}` exited with {status}"
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_spoken_names() {
        assert_eq!(resolve_app("VS Code"), Some(("code", "VS Code")));
        assert_eq!(resolve_app("chrome.exe"), Some(("chrome", "Chrome")));
        assert_eq!(resolve_app(" Spotify "), Some(("spotify:", "Spotify")));
        assert_eq!(resolve_app("calc & del C:\\"), None);
    }

    #[tokio::test]
    async fn unknown_app_rejected_dry_run_ok() {
        let ctx = ToolCtx {
            data_dir: ".".into(),
            fs_read_roots: vec![],
            dry_run: true,
        };
        assert!(
            AppsOpen::new()
                .call(json!({"name": "calc & del C:\\"}), &ctx)
                .await
                .is_err()
        );
        assert_eq!(
            AppsOpen::new()
                .call(json!({"name": "chrome"}), &ctx)
                .await
                .unwrap()
                .summary,
            "Opening Chrome."
        );
    }
}
