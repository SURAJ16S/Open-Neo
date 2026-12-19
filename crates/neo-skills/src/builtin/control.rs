//! Acting on other apps for the user: type, press keys, press buttons by name, scroll, place
//! windows, write the clipboard. All of it runs through the Windows helper.
//!
//! Safety: typing, keys and clicks are governed by the "control" permission in Settings (Ask by
//! default, so a card shows exactly what will be typed and where). The helper refuses to type
//! into a password field or into Neo's own window, never presses a few dangerous shortcuts
//! (Alt+F4, Win+R...), and brings the target window to the front and checks it before acting.
//! The list of controls read from a window is untrusted data, like any screen text.

use async_trait::async_trait;
use neo_core::Tier;
use serde_json::{Value, json};

use super::{spec, winhelper::request};
use crate::{Tool, ToolCtx, ToolError, ToolOutput, ToolResult, ToolSpec, arg_str};

fn target(args: &Value) -> Value {
    args["target"]
        .as_str()
        .map(Value::from)
        .unwrap_or(Value::Null)
}

fn with_target(mut req: Value, args: &Value) -> Value {
    if !target(args).is_null() {
        req["target"] = target(args);
    }
    req
}

fn slow(mut s: ToolSpec) -> ToolSpec {
    s.timeout_ms = 30_000;
    s
}

fn dry(ctx: &ToolCtx, what: String) -> Option<ToolResult<ToolOutput>> {
    ctx.dry_run
        .then(|| Ok(ToolOutput::text(format!("Would {what}."))))
}

/// Append one line per typing action to `<data dir>/actions.log`, so a failure can be read afterwards.
fn log_action(what: &str, outcome: &str) {
    use std::io::Write;
    let dir = std::env::var_os("NEO_DATA_DIR")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE").map(|h| std::path::PathBuf::from(h).join(".neo"))
        });
    if let Some(dir) = dir {
        let _ = std::fs::create_dir_all(&dir);
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("actions.log"))
        {
            let secs = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let _ = writeln!(f, "{secs} {what} => {}", outcome.replace('\n', " "));
        }
    }
}

/// What to tell the user after typing. Only says it worked when the text was read back.
fn typed_summary(v: &Value, fallback: &str) -> String {
    let into = v["into"].as_str().unwrap_or(fallback);
    match v["verified"].as_str() {
        Some("yes") => format!(
            "Typed {} characters into {into} and confirmed they appear there.",
            v["typed"]
        ),
        _ => format!(
            "Sent {} characters to {into}, but that app doesn't let me read its text back, so I can't confirm they arrived. Say so plainly and ask the user to check.",
            v["typed"]
        ),
    }
}

// ---------------------------------------------------------------- input.type

pub struct InputType(ToolSpec);
impl InputType {
    pub fn new() -> Self {
        Self(slow(spec(
            "input.type",
            Tier::Sensitive,
            "Type text into an app, as if on the keyboard. Give target (an app or window name, like \
             'notepad' or 'chrome') to bring that window to the front first; without it the text goes \
             to the window that is already in front. Click or focus the right text box first \
             (ui.click). Never types into password fields.",
            json!({"type": "object", "properties": {
                "text": {"type": "string", "description": "the exact text to type (newlines press Enter)"},
                "submit": {"type": "boolean", "description": "press Enter afterwards"},
                "box": {"type": "string", "description": "name of the text box to type into, like 'first name'"},
                "replace": {"type": "boolean", "description": "with box: replace what the box holds"},
                "target": {"type": "string", "description": "app or window to type into"}
            }, "required": ["text"]}),
            &[
                "type hello world",
                "write this in notepad",
                "type my email address",
            ],
        )))
    }
}

#[async_trait]
impl Tool for InputType {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn call(&self, args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        let text = arg_str(&args, "text")?.to_string();
        if let Some(d) = dry(ctx, format!("type {} characters", text.chars().count())) {
            return d;
        }
        let submit = args["submit"] == true;
        let mut req = json!({"cmd": "input", "action": "type", "text": text, "submit": submit});
        if let Some(b) = args["box"].as_str() {
            req["box"] = b.into();
            req["replace"] = (args["replace"] == true).into();
        }
        let res = request(with_target(req, &args)).await;
        log_action(
            &format!(
                "input.type {} chars target={:?}",
                text.chars().count(),
                args["target"]
            ),
            &format!("{:?}", res.as_ref().map(|v| v.to_string())),
        );
        let v = res?;
        Ok(ToolOutput {
            undo: super::edit::undo_receipt(&v),
            ..ToolOutput::text(typed_summary(&v, "the front window"))
        })
    }
    async fn undo(&self, receipt: &Value, ctx: &ToolCtx) -> ToolResult<()> {
        super::edit::undo_edit(receipt, ctx).await
    }
}

// ---------------------------------------------------------------- input.erase

pub struct InputErase(ToolSpec);
impl InputErase {
    pub fn new() -> Self {
        Self(slow(spec(
            "input.erase",
            Tier::Sensitive,
            "Erase text in the text box the cursor is in. what: 'typed' (what was just typed, or the \
             selection), 'character' or 'word' (count of them, before the cursor), 'line', 'all' (the \
             whole box), or 'text' (one phrase, given as text; add with to replace it). Only works \
             inside a text box: it never deletes files.",
            json!({"type": "object", "properties": {
                "what": {"enum": ["typed", "character", "word", "line", "all", "text"]},
                "count": {"type": "integer", "minimum": 1, "maximum": 200},
                "text": {"type": "string", "description": "the words to erase, for what=text"},
                "with": {"type": "string", "description": "replacement words, for what=text"},
                "target": {"type": "string"}
            }, "required": ["what"]}),
            &[
                "erase that",
                "delete the last word",
                "clear the text box",
                "erase the word hello",
                "replace cat with dog",
            ],
        )))
    }
}

#[async_trait]
impl Tool for InputErase {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn call(&self, args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        let what = arg_str(&args, "what")?.to_string();
        let n = args["count"].as_u64().unwrap_or(1);
        let text = args["text"].as_str().unwrap_or("").trim().to_string();
        let replaced = args["with"].as_str().filter(|s| !s.is_empty());
        if what == "text" && text.is_empty() {
            return Err(ToolError::InvalidArgs("which words should I erase?".into()));
        }
        if let Some(d) = dry(ctx, format!("erase {what} {text}")) {
            return d;
        }
        let mut req = json!({"cmd": "erase", "what": what, "count": n, "text": text});
        if let Some(w) = replaced {
            req["with"] = w.into();
        }
        // Words are picked out exactly (no double space left behind) where the app allows it.
        let exact = if what == "text" {
            let action = if replaced.is_some() {
                "replace"
            } else {
                "delete"
            };
            let mut a = json!({"action": action, "part": "text", "text": text});
            a["with"] = replaced.unwrap_or("").into();
            super::edit::try_edit(&with_target(a, &args)).await
        } else {
            None
        };
        let res = match exact {
            Some(r) => r,
            None => request(with_target(req, &args)).await,
        };
        log_action(
            &format!("input.erase {what} x{n}"),
            &format!("{:?}", res.as_ref().map(|v| v.to_string())),
        );
        let v = res?;
        let place = v["window"].as_str().unwrap_or("the window");
        let thing = match what.as_str() {
            "typed" => "that text".to_string(),
            "all" => "all the text".to_string(),
            "line" => "the line".to_string(),
            "text" => format!("'{text}'"),
            unit if n == 1 => format!("one {unit}"),
            unit => format!("{n} {unit}s"),
        };
        let summary = match v["verified"].as_str() {
            Some("empty") => format!("That text box in {place} was already empty."),
            Some("unknown") => format!(
                "Sent the keys to erase {thing} in {place}, but that app doesn't let me read its text, so I can't confirm it."
            ),
            _ if replaced.is_some() => format!("Replaced {thing} in {place}."),
            _ => format!("Erased {thing} in {place}."),
        };
        Ok(ToolOutput {
            undo: super::edit::undo_receipt(&v),
            ..ToolOutput::text(summary)
        })
    }
    async fn undo(&self, receipt: &Value, ctx: &ToolCtx) -> ToolResult<()> {
        super::edit::undo_edit(receipt, ctx).await
    }
}

// ---------------------------------------------------------------- ui.numbers

pub struct UiNumbers(ToolSpec);
impl UiNumbers {
    pub fn new() -> Self {
        Self(slow(spec(
            "ui.numbers",
            Tier::Benign,
            "Show a number label on everything that can be clicked in the window, so the user can say \
             'click 5' (ui.click with number). Use it when a control has no clear name or you can't \
             find it. The labels go away after a click or a minute.",
            json!({"type": "object", "properties": {
                "action": {"enum": ["show", "hide"]},
                "target": {"type": "string"}
            }}),
            &["show numbers", "what can I click here", "hide the numbers"],
        )))
    }
}

#[async_trait]
impl Tool for UiNumbers {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn call(&self, args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        let action = args["action"].as_str().unwrap_or("show").to_string();
        if let Some(d) = dry(ctx, format!("{action} the number labels")) {
            return d;
        }
        let v = request(with_target(
            json!({"cmd": "numbers", "action": action}),
            &args,
        ))
        .await?;
        Ok(ToolOutput::text(if action == "hide" {
            "Hid the numbers.".into()
        } else {
            format!(
                "Numbered {} things in {}. Say click and the number.",
                v["count"],
                v["window"].as_str().unwrap_or("the window")
            )
        }))
    }
}

// ---------------------------------------------------------------- app.type

pub struct AppType(ToolSpec);
impl AppType {
    pub fn new() -> Self {
        let mut sp = spec(
            "app.type",
            Tier::Sensitive,
            "ONE STEP to type something into an app: opens the app if it is not open, brings it to the \
             front, puts the cursor in its text area, and types. Use this for 'open notepad and type \
             hello', 'write a note in notepad', and 'calculate 7 plus 8 in the calculator'. In the \
             Calculator the text is numbers and words like plus, minus, times, divided by; the answer \
             on the display comes back. In Notepad it goes into a new tab, so the user's own documents \
             are never overwritten. If the user asks you to write or compose something, write the text \
             yourself and pass it as text. To RUN a command in a shell (cmd, powershell, terminal) pass the command as text and submit true: the output comes back. Apps: notepad, calculator, paint, wordpad, cmd, powershell, terminal.",
            json!({"type": "object", "properties": {
                "app": {"type": "string", "description": "notepad, calculator, paint, wordpad, cmd, powershell, terminal, or another open app"},
                "text": {"type": "string", "description": "the text to type, or the sum for the calculator"},
                "submit": {"type": "boolean", "description": "press Enter at the end (calculator: press equals; default yes for the calculator, no otherwise)"}
            }, "required": ["app", "text"]}),
            &[
                "open notepad and type hello",
                "type my to-do list in notepad",
                "write a short note in notepad",
                "calculate 7 plus 8 in the calculator",
                "open calculator and multiply 12 by 3",
                "run ipconfig in command prompt",
                "type dir in powershell and press enter",
            ],
        );
        sp.timeout_ms = 45_000;
        Self(sp)
    }
}

#[async_trait]
impl Tool for AppType {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn call(&self, args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        let app = arg_str(&args, "app")?.to_string();
        let text = arg_str(&args, "text")?.to_string();
        if let Some(d) = dry(
            ctx,
            format!("open {app} and type {} characters", text.chars().count()),
        ) {
            return d;
        }
        let mut req = json!({"cmd": "app_type", "app": app, "text": text});
        if let Some(b) = args["submit"].as_bool() {
            req["submit"] = b.into();
        }
        let res = request(req).await;
        log_action(
            &format!("app.type app={app} {} chars", text.chars().count()),
            &format!("{:?}", res.as_ref().map(|v| v.to_string())),
        );
        let v = res?;
        let summary = match v["display"].as_str() {
            Some(d) if !d.is_empty() => format!("Entered that in the Calculator. It shows {d}."),
            _ => {
                let mut m = typed_summary(&v, &app);
                if v["launched"] == true {
                    m = format!("Opened {app}. {m}");
                }
                if v["new_tab"] == true {
                    m.push_str(" (in a new tab)");
                }
                if let Some(o) = v["output"].as_str().filter(|o| !o.trim().is_empty()) {
                    m.push_str(&format!(" The window now ends with: {}", o.trim()));
                }
                m
            }
        };
        Ok(ToolOutput {
            undo: super::edit::undo_receipt(&v),
            ..ToolOutput::text(summary)
        })
    }
    async fn undo(&self, receipt: &Value, ctx: &ToolCtx) -> ToolResult<()> {
        super::edit::undo_edit(receipt, ctx).await
    }
}

// ---------------------------------------------------------------- input.keys

pub struct InputKeys(ToolSpec);
impl InputKeys {
    pub fn new() -> Self {
        Self(slow(spec(
            "input.keys",
            Tier::Sensitive,
            "Press keys or a shortcut in an app: 'enter', 'ctrl+s', 'ctrl+shift+t', 'alt+left', 'tab', \
             'esc', 'f5', 'ctrl+a ctrl+c' (space separates a sequence). Give target to bring that \
             window to the front first. Alt+F4, Win+R and similar are refused.",
            json!({"type": "object", "properties": {
                "keys": {"type": "string"},
                "target": {"type": "string"}
            }, "required": ["keys"]}),
            &["press enter", "press control s", "save this", "select all"],
        )))
    }
}

#[async_trait]
impl Tool for InputKeys {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn call(&self, args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        let keys = arg_str(&args, "keys")?.to_string();
        if let Some(d) = dry(ctx, format!("press {keys}")) {
            return d;
        }
        let v = request(with_target(
            json!({"cmd": "input", "action": "keys", "keys": keys}),
            &args,
        ))
        .await?;
        Ok(ToolOutput::text(format!(
            "Pressed {} in {}.",
            v["pressed"].as_str().unwrap_or(&keys),
            v["into"].as_str().unwrap_or("the front window")
        )))
    }
}

// ---------------------------------------------------------------- input.scroll

pub struct InputScroll(ToolSpec);
impl InputScroll {
    pub fn new() -> Self {
        Self(slow(spec(
            "input.scroll",
            Tier::Reversible,
            "Scroll the window in front (or the target window): up, down, left or right.",
            json!({"type": "object", "properties": {
                "direction": {"enum": ["up", "down", "left", "right"]},
                "amount": {"type": "integer", "minimum": 1, "maximum": 30, "description": "notches, default 3"},
                "target": {"type": "string"}
            }, "required": ["direction"]}),
            &["scroll down", "scroll up a bit"],
        )))
    }
}

#[async_trait]
impl Tool for InputScroll {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn call(&self, args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        let dir = arg_str(&args, "direction")?.to_string();
        if let Some(d) = dry(ctx, format!("scroll {dir}")) {
            return d;
        }
        let mut req = json!({"cmd": "input", "action": "scroll", "direction": dir});
        if let Some(a) = args["amount"].as_i64() {
            req["amount"] = a.into();
        }
        request(with_target(req, &args)).await?;
        Ok(ToolOutput::text(format!("Scrolled {dir}.")))
    }
}

// ---------------------------------------------------------------- ui.elements / ui.click

pub struct UiElements(ToolSpec);
impl UiElements {
    pub fn new() -> Self {
        Self(slow(spec(
            "ui.elements",
            Tier::Benign,
            "List the buttons, links, tabs, menu items, checkboxes and text boxes in a window, by name, \
             so you can choose what to press with ui.click. Defaults to the window in front.",
            json!({"type": "object", "properties": {"target": {"type": "string"}}}),
            &["what buttons are there", "what can I click here"],
        )))
    }
}

#[async_trait]
impl Tool for UiElements {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn call(&self, args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        if let Some(d) = dry(ctx, "list the controls in the window".into()) {
            return d;
        }
        let v = request(with_target(
            json!({"cmd": "ui", "action": "elements"}),
            &args,
        ))
        .await?;
        let list: Vec<String> = v["elements"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|e| {
                        format!(
                            "{} ({})",
                            e["name"].as_str().unwrap_or("?"),
                            e["type"].as_str().unwrap_or("?")
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ok(ToolOutput {
            summary: format!(
                "Controls in {}: {}",
                v["window"].as_str().unwrap_or("the window"),
                if list.is_empty() {
                    "none found".into()
                } else {
                    list.join("; ")
                }
            ),
            data: v,
            untrusted: true, // names come from the app, which may show web or message content
            undo: None,
        })
    }
}

pub struct UiClick(ToolSpec);
impl UiClick {
    pub fn new() -> Self {
        Self(slow(spec(
            "ui.click",
            Tier::Sensitive,
            "Press a button, link, tab, menu item or checkbox by its name, or put the cursor in a text \
             box (action 'focus'). For 'the second video' or 'third link' give nth and kind instead of name; \
             for a number label shown by ui.numbers give number. Finds the closest name. Use ui.elements first \
             if unsure of the name. If the app has no named control (custom-drawn apps), the visible \
             word is found on screen and clicked instead. Give target to bring that window to the front first.",
            json!({"type": "object", "properties": {
                "name": {"type": "string", "description": "the control's visible name, like 'Save' or 'Search'"},
                "nth": {"type": "integer", "description": "position on screen, 1 is first, -1 last"},
                "kind": {"enum": ["link", "video", "result", "button", "tab", "item", "option", "checkbox", "box"]},
                "number": {"type": "integer", "description": "number label to click"},
                "action": {"enum": ["click", "focus"]},
                "target": {"type": "string"}
            }}),
            &[
                "click save",
                "press the ok button",
                "click on search",
                "click the second video",
                "click 5",
            ],
        )))
    }
}

#[async_trait]
impl Tool for UiClick {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn call(&self, args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        let action = args["action"].as_str().unwrap_or("click").to_string();
        let by_place =
            args["number"].is_i64() || (args["nth"].is_i64() && args["kind"].is_string());
        let name = match args["name"].as_str().map(str::trim) {
            Some(n) if !n.is_empty() => n.to_string(),
            _ if args["number"].is_i64() => args["number"].to_string(),
            _ if by_place => format!(
                "{} {}",
                args["kind"].as_str().unwrap_or("item"),
                args["nth"]
            ),
            _ => {
                return Err(ToolError::InvalidArgs(
                    "which control? give its name".into(),
                ));
            }
        };
        if let Some(d) = dry(ctx, format!("{action} '{name}'")) {
            return d;
        }
        let mut req = json!({"cmd": "ui", "action": action, "name": name});
        for k in ["number", "nth", "kind"] {
            if by_place && !args[k].is_null() {
                req[k] = args[k].clone();
            }
        }
        let res = request(with_target(req, &args)).await;
        log_action(
            &format!("ui.click '{name}'"),
            &format!("{:?}", res.as_ref().map(|v| v.to_string())),
        );
        let v = match res {
            Ok(v) => v,
            Err(e) if action == "click" && !by_place && missing_control(&e) => {
                // Not a named control and not readable text: maybe an icon. Look at the screen.
                return match visual_click(ctx, &args, &name, None).await {
                    Ok(v) => Ok(ToolOutput::text(visual_summary(&v))),
                    Err(_) => Err(e),
                };
            }
            Err(e) => return Err(e),
        };
        let summary = if v["how"]
            .as_str()
            .is_some_and(|h| h.contains("text on screen"))
        {
            screen_click_summary(&v)
        } else if action == "focus" {
            format!(
                "Selected the {} '{}'.",
                v["type"].as_str().unwrap_or("control"),
                v["focused"].as_str().unwrap_or(&name)
            )
        } else {
            format!(
                "{} '{}' in {}.",
                match v["how"].as_str().unwrap_or("clicked") {
                    "pressed" => "Pressed",
                    "toggled" => "Toggled",
                    "selected" => "Selected",
                    "opened" => "Opened",
                    _ => "Clicked",
                },
                v["control"].as_str().unwrap_or(&name),
                v["window"].as_str().unwrap_or("the window")
            )
        };
        Ok(ToolOutput::text(summary))
    }
}

// ---------------------------------------------------------------- visual lookup (icons)

/// A point from the vision model's reply: `{"x":..,"y":..}` or a box; either pixels or 0-1000.
pub(crate) fn parse_point(answer: &str, w: f64, h: f64) -> Option<(f64, f64)> {
    let a = answer.find('{')?;
    let b = answer.rfind('}')?;
    let v: Value = serde_json::from_str(answer.get(a..=b)?).ok()?;
    if v["found"] == false {
        return None;
    }
    let num = |k: &str| v[k].as_f64();
    let (x, y) = match (num("x"), num("y")) {
        (Some(x), Some(y)) => (x, y),
        _ => {
            let bb = v["bbox_2d"].as_array().or_else(|| v["bbox"].as_array())?;
            let n: Vec<f64> = bb.iter().filter_map(|n| n.as_f64()).collect();
            if n.len() < 4 {
                return None;
            }
            ((n[0] + n[2]) / 2.0, (n[1] + n[3]) / 2.0)
        }
    };
    // The prompt asks for a 0-1000 grid (Qwen3-VL's native format). A value beyond 1000 can only
    // be pixels.
    if x <= 1000.0 && y <= 1000.0 {
        Some((x / 1000.0 * w, y / 1000.0 * h))
    } else {
        Some((x, y))
    }
}

/// Ask the vision model where something is in the window and click it. The picture is deleted
/// straight away. Returns the helper's click result plus where it clicked.
async fn visual_click(
    ctx: &ToolCtx,
    args: &Value,
    what: &str,
    button: Option<&str>,
) -> ToolResult<Value> {
    use base64::Engine as _;
    if let Some((_, crate::permissions::Mode::Block)) =
        crate::permissions::mode_for(&ctx.data_dir, "screen.read", &json!({}))
    {
        return Err(ToolError::Denied(
            "looking at the screen is turned off in Settings, so I can't find it visually".into(),
        ));
    }
    let cfg = neo_core::NeoConfig::load(None).unwrap_or_default();
    let llm = neo_llm::OllamaLlm::new(
        &cfg.llm.base_url,
        &cfg.llm.keep_alive,
        std::time::Duration::from_millis(cfg.llm.request_timeout_ms),
    );
    let installed = llm.list_models().await.unwrap_or_default();
    let configured = std::fs::read_to_string(ctx.data_dir.join("settings.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v["vision_model"].as_str().map(str::to_string));
    let model =
        super::capture::pick_vision_model(&installed, configured.as_deref()).ok_or_else(|| {
            ToolError::Failed("no vision model is installed, so I can't find icons visually".into())
        })?;
    let dir = ctx.data_dir.join("captures");
    let _ = std::fs::create_dir_all(&dir);
    let file = dir.join(format!("find-{}.png", uuid::Uuid::new_v4()));
    let shot = request(with_target(
        json!({"cmd": "window_shot", "path": file.to_string_lossy(), "max_width": 1280}),
        args,
    ))
    .await;
    let outcome = async {
        let shot = shot?;
        let (iw, ih) = (shot["width"].as_f64().unwrap_or(1.0), shot["height"].as_f64().unwrap_or(1.0));
        let (left, top) = (shot["left"].as_f64().unwrap_or(0.0), shot["top"].as_f64().unwrap_or(0.0));
        let (rw, rh) = (
            shot["region_width"].as_f64().unwrap_or(iw),
            shot["region_height"].as_f64().unwrap_or(ih),
        );
        let b64 = base64::engine::general_purpose::STANDARD.encode(
            std::fs::read(&file).map_err(|e| ToolError::Failed(format!("reading the picture: {e}")))?,
        );
        let prompt = format!(
            "This is a screenshot of an app window. Locate the {what}. Output its bounding box as JSON: \
             {{\"bbox_2d\": [x1, y1, x2, y2]}} in 0-1000 relative coordinates (0,0 is the top-left corner of \
             the image, 1000,1000 the bottom-right). If it is not in the picture, output {{\"found\": false}}."
        );
        let answer = llm
            .describe_image(&model, &prompt, &[b64])
            .await
            .map_err(|e| ToolError::Failed(format!("the vision model failed: {e}")))?;
        let (px, py) = parse_point(&answer, iw, ih)
            .ok_or_else(|| {
                ToolError::Failed(format!(
                    "I can't see the {what} in {} (vision model said: {})",
                    shot["window"].as_str().unwrap_or("the window"),
                    answer.chars().take(120).collect::<String>().replace('\n', " ")
                ))
            })?;
        let sx = (left + px / iw * rw).round() as i64;
        let sy = (top + py / ih * rh).round() as i64;
        let mut req = json!({"cmd": "click_at", "x": sx, "y": sy});
        if let Some(b) = button {
            req["button"] = b.into();
        }
        let mut v = request(with_target(req, args)).await?;
        v["how"] = "visual".into();
        v["what"] = what.into();
        Ok::<Value, ToolError>(v)
    }
    .await;
    let _ = std::fs::remove_file(&file);
    outcome
}

fn visual_summary(v: &Value) -> String {
    format!(
        "Clicked what looks like the {} in {} (found by looking at the screen, so check it). {}",
        v["what"].as_str().unwrap_or("item"),
        v["window"].as_str().unwrap_or("the window"),
        if v["changed"] == true {
            "The screen changed afterwards."
        } else {
            "Nothing on the screen changed, so it may not have worked."
        }
    )
}

fn missing_control(e: &ToolError) -> bool {
    let m = e.to_string();
    m.contains("can't find a control") || m.contains("can't see the text")
}

// ---------------------------------------------------------------- screen.find / screen.click

/// What happened after clicking text found on screen. Says whether the screen changed.
fn screen_click_summary(v: &Value) -> String {
    let what = v["text"].as_str().unwrap_or("that text");
    let win = v["window"].as_str().unwrap_or("the window");
    let verb = match v["how"].as_str() {
        Some("double") => "Double-clicked",
        Some("right") => "Right-clicked",
        _ => "Clicked",
    };
    let mut s = format!("{verb} the text '{what}' in {win}");
    if v["matches"].as_u64().unwrap_or(1) > 1 {
        s.push_str(&format!(" (one of {} places with that word)", v["matches"]));
    }
    s.push_str(if v["changed"] == true {
        ". The screen changed afterwards."
    } else {
        ". Nothing on the screen changed, so it may not have worked; check with screen_read."
    });
    s
}

pub struct ScreenFind(ToolSpec);
impl ScreenFind {
    pub fn new() -> Self {
        Self(slow(spec(
            "screen.find",
            Tier::Benign,
            "Find where some text is on the screen (reads the pixels, so it works in any app, even \
             ones with no named buttons). Returns each place the text appears, with x,y of its centre. \
             Give target to look in a specific window.",
            json!({"type": "object", "properties": {
                "text": {"type": "string", "description": "the word or short phrase to look for"},
                "target": {"type": "string", "description": "app or window to look in"}
            }, "required": ["text"]}),
            &[
                "where is the apps button",
                "do you see the word download on screen",
            ],
        )))
    }
}

#[async_trait]
impl Tool for ScreenFind {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn call(&self, args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        let text = arg_str(&args, "text")?.to_string();
        if let Some(d) = dry(ctx, format!("look for '{text}' on screen")) {
            return d;
        }
        let v = request(with_target(
            json!({"cmd": "screen_find", "text": text}),
            &args,
        ))
        .await?;
        let n = v["count"].as_u64().unwrap_or(0);
        let summary = if n == 0 {
            format!(
                "I can't see '{text}' in {}.",
                v["window"].as_str().unwrap_or("the window")
            )
        } else {
            let list = v["matches"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|m| {
                            format!(
                                "'{}' at ({}, {})",
                                m["text"].as_str().unwrap_or(""),
                                m["x"],
                                m["y"]
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("; ")
                })
                .unwrap_or_default();
            format!(
                "Found {n} place(s) in {}: {list}.",
                v["window"].as_str().unwrap_or("the window")
            )
        };
        Ok(ToolOutput {
            summary,
            data: v,
            untrusted: true, // the words come from whatever is on screen
            undo: None,
        })
    }
}

pub struct ScreenClick(ToolSpec);
impl ScreenClick {
    pub fn new() -> Self {
        Self(slow(spec(
            "screen.click",
            Tier::Sensitive,
            "Click on some visible text: finds the word on the screen (reads the pixels) and clicks \
             its centre with the mouse. Works in ANY app, including ones with no named buttons. Use \
             it when ui_click can't find a control, or for 'click Apps in Settings'. Give target (the \
             app/window) so the right window is in front. nth picks the 2nd, 3rd... match; button is \
             left (default), right or double. The result says whether the screen changed.",
            json!({"type": "object", "properties": {
                "text": {"type": "string", "description": "the visible word or short phrase to click, like 'Apps'"},
                "target": {"type": "string", "description": "app or window, like 'settings'"},
                "nth": {"type": "integer", "minimum": 1, "description": "which match when the text appears more than once (default 1: the best, top-left one)"},
                "button": {"enum": ["left", "right", "double"]}
            }, "required": ["text"]}),
            &[
                "click apps in settings",
                "click on downloads",
                "right click the file name",
                "double click the folder",
            ],
        )))
    }
}

#[async_trait]
impl Tool for ScreenClick {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn call(&self, args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        let text = arg_str(&args, "text")?.to_string();
        if let Some(d) = dry(ctx, format!("click the text '{text}' on screen")) {
            return d;
        }
        let mut req = json!({"cmd": "screen_click", "text": text});
        if let Some(n) = args["nth"].as_u64() {
            req["nth"] = n.into();
        }
        if let Some(b) = args["button"].as_str() {
            req["button"] = b.into();
        }
        let mut res = request(with_target(req, &args)).await;
        if let Err(e) = &res
            && missing_control(e)
            && args["visual"] != false
        {
            // If looking fails too, keep the original, clearer error.
            if let Ok(v) = visual_click(ctx, &args, &text, args["button"].as_str()).await {
                log_action(&format!("screen.click '{text}' (visual)"), &v.to_string());
                return Ok(ToolOutput::text(visual_summary(&v)));
            }
        }
        log_action(
            &format!("screen.click '{text}' target={:?}", args["target"]),
            &format!("{:?}", res.as_ref().map(|v| v.to_string())),
        );
        let v = std::mem::replace(&mut res, Ok(Value::Null))?;
        Ok(ToolOutput::text(screen_click_summary(&v)))
    }
}

// ---------------------------------------------------------------- nav.go

pub struct NavGo(ToolSpec);
impl NavGo {
    pub fn new() -> Self {
        Self(slow(spec(
            "nav.go",
            Tier::Sensitive,
            "Go back, forward or up a level in the app in front (or the one named in target): presses \
             the app's own Back/Forward button if it has one, otherwise Alt+Left / Alt+Right / Alt+Up. \
             Use for 'go back', 'go forward', 'previous page', 'go up a folder'. Says whether the \
             screen changed.",
            json!({"type": "object", "properties": {
                "direction": {"enum": ["back", "forward", "up"]},
                "target": {"type": "string", "description": "app or window; default the one in front"}
            }, "required": ["direction"]}),
            &[
                "go back",
                "go forward",
                "previous page",
                "go up one folder",
                "back",
            ],
        )))
    }
}

#[async_trait]
impl Tool for NavGo {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn call(&self, args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        let dir = arg_str(&args, "direction")?.to_string();
        if let Some(d) = dry(ctx, format!("go {dir}")) {
            return d;
        }
        let res = request(with_target(json!({"cmd": "nav", "direction": dir}), &args)).await;
        log_action(
            &format!("nav.go {dir} target={:?}", args["target"]),
            &format!("{:?}", res.as_ref().map(|v| v.to_string())),
        );
        let v = res?;
        Ok(ToolOutput::text(format!(
            "Went {dir} in {} using {}. {}",
            v["window"].as_str().unwrap_or("the window"),
            v["how"].as_str().unwrap_or("a shortcut"),
            if v["changed"] == true {
                "The screen changed afterwards."
            } else {
                "Nothing on the screen changed: there may be nothing to go back to."
            }
        )))
    }
}

// ---------------------------------------------------------------- window.locate / window.arrange

pub struct WindowLocate(ToolSpec);
impl WindowLocate {
    pub fn new() -> Self {
        Self(spec(
            "window.locate",
            Tier::Benign,
            "Find a window and say where it is: position, size, minimized/maximized, and whether it is in front.",
            json!({"type": "object", "properties": {"target": {"type": "string"}}}),
            &["where is chrome", "is notepad open"],
        ))
    }
}

#[async_trait]
impl Tool for WindowLocate {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn call(&self, args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        if let Some(d) = dry(ctx, "locate the window".into()) {
            return d;
        }
        let v = request(with_target(json!({"cmd": "locate"}), &args)).await?;
        Ok(ToolOutput {
            summary: format!(
                "{} ({}) is {}, {}x{} at {},{}{}.",
                v["title"].as_str().unwrap_or("The window"),
                v["app"].as_str().unwrap_or("?"),
                v["state"].as_str().unwrap_or("open"),
                v["width"],
                v["height"],
                v["x"],
                v["y"],
                if v["in_front"] == true {
                    ", in front"
                } else {
                    ""
                }
            ),
            data: v,
            untrusted: true, // the title can carry web page text
            undo: None,
        })
    }
}

pub struct WindowArrange(ToolSpec);
impl WindowArrange {
    pub fn new() -> Self {
        Self(spec(
            "window.arrange",
            Tier::Reversible,
            "Place a window on the screen: left half, right half, top half, bottom half, centered, or maximized.",
            json!({"type": "object", "properties": {
                "how": {"enum": ["left", "right", "top", "bottom", "center", "maximize"]},
                "target": {"type": "string"}
            }, "required": ["how"]}),
            &[
                "snap this window left",
                "put chrome on the right",
                "center this window",
            ],
        ))
    }
}

#[async_trait]
impl Tool for WindowArrange {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn call(&self, args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        let how = arg_str(&args, "how")?.to_string();
        if let Some(d) = dry(ctx, format!("place the window ({how})")) {
            return d;
        }
        let v = request(with_target(json!({"cmd": "arrange", "how": how}), &args)).await?;
        Ok(ToolOutput::text(format!(
            "Put {} on the {how}.",
            v["title"].as_str().unwrap_or("the window")
        )))
    }
}

// ---------------------------------------------------------------- clipboard.write

pub struct ClipboardWrite(ToolSpec);
impl ClipboardWrite {
    pub fn new() -> Self {
        Self(spec(
            "clipboard.write",
            Tier::Reversible,
            "Put text on the clipboard so the user can paste it.",
            json!({"type": "object", "properties": {"text": {"type": "string"}}, "required": ["text"]}),
            &["copy this to the clipboard"],
        ))
    }
}

#[async_trait]
impl Tool for ClipboardWrite {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn call(&self, args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        let text = arg_str(&args, "text")?.to_string();
        if text.chars().count() > 20_000 {
            return Err(ToolError::InvalidArgs(
                "too long for the clipboard (20000 characters max)".into(),
            ));
        }
        if let Some(d) = dry(ctx, "copy text to the clipboard".into()) {
            return d;
        }
        request(json!({"cmd": "clipboard_set", "text": text})).await?;
        Ok(ToolOutput::text("Copied to the clipboard."))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builtin::registry;

    #[test]
    fn reads_points_from_vision_replies() {
        // 0-1000 grid on a big image
        let (x, y) = parse_point(r#"{"x": 500, "y": 250}"#, 1280.0, 720.0).unwrap();
        assert_eq!((x.round(), y.round()), (640.0, 180.0));
        // pixels beyond the grid
        let (x, y) = parse_point("ok {\"x\": 1200, \"y\": 640}", 1280.0, 720.0).unwrap();
        assert_eq!((x, y), (1200.0, 640.0));
        // a box
        let (x, y) = parse_point(r#"{"bbox_2d": [100, 100, 200, 300]}"#, 1280.0, 720.0).unwrap();
        assert!(
            (x - 192.0).abs() < 1.0 && (y - 144.0).abs() < 1.0,
            "{x} {y}"
        );
        assert!(parse_point(r#"{"found": false}"#, 1280.0, 720.0).is_none());
        assert!(parse_point("no idea", 1280.0, 720.0).is_none());
    }

    #[test]
    fn registered_with_the_right_tiers() {
        let r = registry();
        for (name, tier) in [
            ("input.type", Tier::Sensitive),
            ("input.keys", Tier::Sensitive),
            ("app.type", Tier::Sensitive),
            ("ui.click", Tier::Sensitive),
            ("screen.click", Tier::Sensitive),
            ("nav.go", Tier::Sensitive),
            ("screen.find", Tier::Benign),
            ("ui.elements", Tier::Benign),
            ("window.locate", Tier::Benign),
            ("window.arrange", Tier::Reversible),
            ("input.scroll", Tier::Reversible),
            ("clipboard.write", Tier::Reversible),
        ] {
            assert_eq!(r.get(name).unwrap().spec().tier, tier, "{name}");
        }
    }

    /// Drives two throwaway apps launched by the test (a fresh console window and Calculator),
    /// never the user's own windows: type, press keys, click by name, place, locate, refusals.
    /// `cargo test -p neo-skills live_control -- --ignored --nocapture`
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn live_control() {
        use std::time::Duration;
        let h = |v: Value| async move { request(v).await };
        let wait_for = |t: &'static str| async move {
            for _ in 0..40 {
                tokio::time::sleep(Duration::from_millis(400)).await;
                if request(json!({"cmd":"locate","target":t})).await.is_ok() {
                    tokio::time::sleep(Duration::from_millis(1200)).await;
                    return true;
                }
            }
            false
        };
        // --- a console window of our own: typing, keys, placement
        std::process::Command::new("powershell")
            .args([
                "-NoProfile",
                "-Command",
                "Start-Process cmd.exe -ArgumentList '/k','title NeoTestCmd'",
            ])
            .status()
            .unwrap();
        assert!(wait_for("NeoTestCmd").await, "console did not open");
        let marker = std::env::temp_dir().join("neo_control_test.txt");
        let _ = std::fs::remove_file(&marker);
        let line = format!("echo NEO-OK-123> \"{}\"\n", marker.display());
        let t = h(json!({"cmd":"input","action":"type","text":line,"target":"NeoTestCmd"}))
            .await
            .unwrap();
        println!("typed {} chars into {}", t["typed"], t["into"]);
        tokio::time::sleep(Duration::from_millis(1200)).await;
        let ran = std::fs::read_to_string(&marker).unwrap_or_default();
        println!("the typed command wrote: {:?}", ran.trim());
        assert!(ran.contains("NEO-OK-123"), "typed command did not run");
        // Keys: Up recalls the last line, Enter runs it again (delete the file first to see it re-created).
        let _ = std::fs::remove_file(&marker);
        let k = h(json!({"cmd":"input","action":"keys","keys":"up enter","target":"NeoTestCmd"}))
            .await
            .unwrap();
        println!("keys: {}", k["pressed"]);
        tokio::time::sleep(Duration::from_millis(1200)).await;
        assert!(marker.exists(), "up+enter did not re-run the command");
        let _ = std::fs::remove_file(&marker);
        h(json!({"cmd":"arrange","how":"right","target":"NeoTestCmd"}))
            .await
            .unwrap();
        let l = h(json!({"cmd":"locate","target":"NeoTestCmd"}))
            .await
            .unwrap();
        println!(
            "after snap right: x={} width={} state={}",
            l["x"], l["width"], l["state"]
        );
        assert!(l["x"].as_i64().unwrap() > 300);
        let bad =
            h(json!({"cmd":"input","action":"keys","keys":"alt+f4","target":"NeoTestCmd"})).await;
        println!("alt+f4: {:?}", bad.as_ref().err().map(|e| e.to_string()));
        assert!(bad.is_err());
        let _ =
            h(json!({"cmd":"input","action":"type","text":"exit\n","target":"NeoTestCmd"})).await;

        // --- Calculator: click controls by name
        std::process::Command::new("cmd")
            .args(["/C", "start", "", "calc"])
            .status()
            .unwrap();
        assert!(wait_for("Calculator").await, "Calculator did not open");
        let els = h(json!({"cmd":"ui","action":"elements","target":"Calculator"}))
            .await
            .unwrap();
        println!(
            "calculator controls: {}",
            els["elements"]
                .as_array()
                .unwrap()
                .iter()
                .take(10)
                .map(|e| e["name"].to_string())
                .collect::<Vec<_>>()
                .join(", ")
        );
        for b in ["Seven", "Plus", "Eight", "Equals"] {
            let c = h(json!({"cmd":"ui","action":"click","name":b,"target":"Calculator"}))
                .await
                .unwrap();
            println!("  {} -> {}", c["control"], c["how"]);
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
        let shown = h(json!({"cmd":"screen","mode":"auto"})).await.unwrap();
        let t = shown["text"].as_str().unwrap_or_default();
        println!(
            "calculator shows: {}",
            t.chars().take(80).collect::<String>().replace('\n', " | ")
        );
        assert!(t.contains("15"), "7+8 should show 15");
        // Typing while a button is selected must be refused.
        let refused =
            h(json!({"cmd":"input","action":"type","text":"x","target":"Calculator"})).await;
        println!(
            "type into a button: {:?}",
            refused.as_ref().err().map(|e| e.to_string())
        );
        assert!(refused.is_err());
        let nf =
            h(json!({"cmd":"ui","action":"click","name":"no such button","target":"Calculator"}))
                .await;
        assert!(nf.is_err());
        let _ = h(json!({"cmd":"window","action":"close","target":"Calculator"})).await;
    }

    /// Calculator through the single `app.type` step. `cargo test -p neo-skills live_app_type_calc -- --ignored --nocapture`
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn live_app_type_calc() {
        let h = |v: Value| async move { request(v).await };
        let _ = h(json!({"cmd":"window","action":"close","target":"calculator"})).await;
        tokio::time::sleep(std::time::Duration::from_millis(800)).await;
        for (text, want) in [
            ("7 plus 8", "15"),
            ("12 times 3", "36"),
            ("100 divided by 4", "25"),
            ("9 minus 10", "-1"),
        ] {
            let v = h(json!({"cmd":"app_type","app":"calculator","text":text}))
                .await
                .unwrap();
            println!(
                "{text:>18} -> display {:?} (launched {})",
                v["display"], v["launched"]
            );
            assert_eq!(
                v["display"]
                    .as_str()
                    .unwrap_or_default()
                    .replace('\u{2212}', "-"),
                want,
                "{text}"
            );
        }
        let _ = h(json!({"cmd":"window","action":"close","target":"calculator"})).await;
    }

    /// A throwaway console that this test starts: type a command, press Enter, and prove it ran.
    /// `cargo test -p neo-skills live_app_type_console -- --ignored --nocapture`
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn live_app_type_console() {
        use std::time::Duration;
        let marker = std::env::temp_dir().join("neo_app_type_test.txt");
        let _ = std::fs::remove_file(&marker);
        std::process::Command::new("powershell")
            .args([
                "-NoProfile",
                "-Command",
                "Start-Process cmd.exe -ArgumentList '/k','title NeoTestCmd2'",
            ])
            .status()
            .unwrap();
        tokio::time::sleep(Duration::from_millis(2500)).await;
        let cmd = format!("echo NEO-RAN-OK> \"{}\"", marker.display());
        let v = request(json!({"cmd":"app_type","app":"NeoTestCmd2","text":cmd,"submit":true}))
            .await
            .unwrap();
        println!("result: {v}");
        tokio::time::sleep(Duration::from_millis(1200)).await;
        let ran = std::fs::read_to_string(&marker)
            .unwrap_or_default()
            .contains("NEO-RAN-OK");
        let _ = request(json!({"cmd":"window","action":"close","target":"NeoTestCmd2"})).await;
        let _ = std::fs::remove_file(&marker);
        assert!(ran, "the command did not run");
        assert_ne!(v["verified"], "no");
        println!("verified = {}", v["verified"]);
    }

    /// Find the word "Apps" with OCR and click it, in a Settings window this test opens itself
    /// (skipped if the user already has Settings open). Navigation only; closes it afterwards.
    /// `cargo test -p neo-skills live_screen_click -- --ignored --nocapture`
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn live_screen_click() {
        use std::time::Duration;
        if request(json!({"cmd":"locate","target":"Settings"}))
            .await
            .is_ok()
        {
            println!("a Settings window is already open: skipping so nothing of yours is touched");
            return;
        }
        std::process::Command::new("powershell")
            .args(["-NoProfile", "-Command", "Start-Process ms-settings:"])
            .status()
            .unwrap();
        let mut up = false;
        for _ in 0..40 {
            tokio::time::sleep(Duration::from_millis(500)).await;
            if request(json!({"cmd":"locate","target":"Settings"}))
                .await
                .is_ok()
            {
                up = true;
                break;
            }
        }
        assert!(up, "Settings did not open");
        tokio::time::sleep(Duration::from_millis(2500)).await;
        let found = request(json!({"cmd":"screen_find","text":"Apps","target":"Settings"})).await;
        println!("find: {found:?}");
        let clicked =
            request(json!({"cmd":"screen_click","text":"Apps","target":"Settings"})).await;
        println!("click: {clicked:?}");
        tokio::time::sleep(Duration::from_millis(1200)).await;
        let page = request(json!({"cmd":"screen","mode":"ocr"})).await.unwrap();
        let text = page["text"].as_str().unwrap_or_default().to_lowercase();
        println!(
            "page title: {} | mentions installed apps: {}",
            page["title"],
            text.contains("installed apps") || text.contains("advanced app settings")
        );
        let _ = request(json!({"cmd":"window","action":"close","target":"Settings"})).await;
        let c = clicked.unwrap();
        assert_eq!(c["clicked"], true);
        assert_eq!(
            c["changed"], true,
            "the screen did not change after the click"
        );
        assert!(
            text.contains("installed apps")
                || text.contains("advanced app settings")
                || text.contains("default apps"),
            "Apps page not shown: {text}"
        );
    }

    /// Windows Settings that this session opened: click Apps, go back, icon synonym, visual lookup.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn live_icons() {
        use std::time::Duration;
        let ctx = ToolCtx {
            data_dir: std::env::temp_dir(),
            fs_read_roots: vec![],
            dry_run: false,
        };
        let pause = || tokio::time::sleep(Duration::from_millis(1500));
        let ui = |n: &'static str| async move {
            request(json!({"cmd":"ui","action":"click","name":n,"target":"Settings"})).await
        };
        println!(
            "1 click Apps: {:?}",
            ui("Apps").await.map(|v| v.to_string())
        );
        pause().await;
        let t = request(json!({"cmd":"screen","mode":"ocr"})).await.unwrap();
        println!(
            "  page now: {}",
            t["text"]
                .as_str()
                .unwrap_or("")
                .chars()
                .take(120)
                .collect::<String>()
                .replace('\n', " | ")
        );
        let back = request(json!({"cmd":"nav","direction":"back","target":"Settings"})).await;
        println!("2 go back: {:?}", back.map(|v| v.to_string()));
        pause().await;
        let t = request(json!({"cmd":"screen","mode":"ocr"})).await.unwrap();
        println!(
            "  page now: {}",
            t["text"]
                .as_str()
                .unwrap_or("")
                .chars()
                .take(120)
                .collect::<String>()
                .replace('\n', " | ")
        );
        println!(
            "3 synonym 'magnifying glass': {:?}",
            ui("magnifying glass").await.map(|v| v.to_string())
        );
        pause().await;
        // visual lookup: each click has a result that can be checked from the page text
        let page = || async {
            request(json!({"cmd":"screen","mode":"ocr"})).await.unwrap()["text"]
                .as_str()
                .unwrap_or("")
                .to_lowercase()
        };
        let r = visual_click(
            &ctx,
            &json!({"target":"Settings"}),
            "menu item labelled Bluetooth & devices in the left navigation list",
            None,
        )
        .await;
        println!("4a visual Bluetooth item: {:?}", r.map(|v| v.to_string()));
        pause().await;
        let p = page().await;
        println!(
            "   page mentions add device: {}",
            p.contains("add device") || p.contains("devices")
        );
        let r = visual_click(
            &ctx,
            &json!({"target":"Settings"}),
            "back arrow button",
            None,
        )
        .await;
        println!("4b visual back arrow: {:?}", r.map(|v| v.to_string()));
        pause().await;
        let p2 = page().await;
        println!(
            "   back at the main page (no 'add device'): {}",
            !p2.contains("add device")
        );
        let r = visual_click(
            &ctx,
            &json!({"target":"Settings"}),
            "magnifying glass icon of the search box",
            None,
        )
        .await;
        println!("4c visual magnifier: {:?}", r.map(|v| v.to_string()));
    }

    /// How well the icon dictionary covers what people call common icons.
    /// `cargo test -p neo-skills live_icon_names -- --ignored --nocapture`
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn live_icon_names() {
        let cases = [
            ("magnifying glass icon", "search"),
            ("the magnifier", "search"),
            ("three dots", "more options"),
            ("ellipsis menu", "more options"),
            ("gear icon", "settings"),
            ("cog", "settings"),
            ("hamburger menu", "menu"),
            ("three lines", "menu"),
            ("trash can", "delete"),
            ("recycle bin icon", "delete"),
            ("x", "close"),
            ("cross button", "close"),
            ("back arrow", "back"),
            ("left arrow", "back"),
            ("plus sign", "add"),
            ("pencil icon", "edit"),
            ("bell icon", "notifications"),
            ("floppy disk", "save"),
            ("house icon", "home"),
            ("paper plane", "send"),
            ("paperclip", "attach"),
            ("funnel", "filter"),
            ("heart icon", "like"),
            ("padlock", "lock"),
            ("person icon", "account"),
            ("profile picture", "profile"),
            ("envelope icon", "mail"),
            ("speaker icon", "volume"),
            ("microphone", "microphone"),
            ("camera icon", "camera"),
            ("star", "favorite"),
            ("share icon", "share"),
            ("refresh button", "refresh"),
            ("reload", "reload"),
            ("printer", "print"),
            ("download arrow", "download"),
            ("folder icon", "folder"),
            ("question mark", "help"),
            ("info icon", "info"),
            ("tick", "ok"),
            ("bookmark", "bookmark"),
            ("pin", "pin"),
            ("eye icon", "show"),
            ("sun icon", "brightness"),
            ("moon", "dark mode"),
            ("wifi icon", "wi-fi"),
            ("battery icon", "battery"),
            ("clock icon", "clock"),
            ("calendar icon", "calendar"),
            ("sidebar icon", "sidebar"),
            ("chevron", "expand"),
            ("zoom in", "zoom in"),
            ("emoji", "emoji"),
            ("undo arrow", "undo"),
            ("scissors", "cut"),
            ("play button", "play"),
            ("fast forward", "skip"),
        ];
        let mut miss = Vec::new();
        for (say, want) in cases {
            let v = request(json!({"cmd":"icon_names","name":say}))
                .await
                .unwrap();
            let names: Vec<String> = v["names"]
                .as_array()
                .unwrap()
                .iter()
                .map(|n| n.as_str().unwrap().to_string())
                .collect();
            if !names.iter().any(|n| n == want) {
                miss.push(format!("{say} -> {names:?}"));
            }
        }
        println!(
            "icon phrases covered: {}/{}",
            cases.len() - miss.len(),
            cases.len()
        );
        for m in &miss {
            println!("  MISS {m}");
        }
        assert!(miss.is_empty(), "{miss:?}");
    }
}
