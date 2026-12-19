//! Screenshots, camera photos, and "look and tell me what you see".
//!
//! Photos and screenshots go to `Pictures\Neo`. Looking (`vision.look`) captures into a
//! temporary file, asks a local vision model about it through Ollama, and deletes the file:
//! the picture never leaves the PC and isn't kept. Anything the camera or screen shows is
//! other people's content, so the answer is marked untrusted.

use std::path::PathBuf;

use async_trait::async_trait;
use neo_core::Tier;
use serde_json::{Value, json};

use super::{spec, winhelper::request};
use crate::{Tool, ToolCtx, ToolError, ToolOutput, ToolResult, ToolSpec};

/// Vision-capable model families, best first, matched against installed Ollama model names.
const VISION_MODELS: &[&str] = &[
    "qwen3-vl",
    "qwen2.5vl",
    "gemma3",
    "llama3.2-vision",
    "minicpm-v",
    "llava",
    "moondream",
];

/// The model Neo recommends installing for vision.
pub const RECOMMENDED_VISION_MODEL: &str = "qwen3-vl:4b-instruct";

fn stamp() -> String {
    chrono::Local::now().format("%Y%m%d-%H%M%S").to_string()
}

/// `Pictures\Neo` in the user's profile.
fn pictures_dir() -> PathBuf {
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join("Pictures").join("Neo")
}

fn path_str(p: &std::path::Path) -> String {
    p.to_string_lossy().into_owned()
}

/// Pick the installed vision model: `settings.json` `vision_model`, else the best match.
/// What the live camera asks the vision model. Written to stop a small model inventing things:
/// only what is plainly visible, no guessing about intent, mood, sleep or unreadable text.
pub const LIVE_CAMERA_PROMPT: &str = "Describe this camera image in at most two short, plain sentences: who or what is the main subject and what they are doing or holding, then the one or two most obvious objects. Mention only what is clearly visible. Do not describe patterns or small details, and do not guess intent, mood, or whether someone is asleep (looking down is not sleeping). Do not mention text unless it is clearly readable. If something is dark, blurry or cut off, say it is unclear. If no person is visible, say so.";

pub fn pick_vision_model(installed: &[String], configured: Option<&str>) -> Option<String> {
    if let Some(m) = configured.filter(|m| !m.is_empty()) {
        return Some(m.to_string());
    }
    VISION_MODELS
        .iter()
        .find_map(|fam| installed.iter().find(|m| m.starts_with(fam)).cloned())
}

// ---------------------------------------------------------------- screenshot

pub struct ScreenCapture(ToolSpec);
impl ScreenCapture {
    pub fn new() -> Self {
        let mut s = spec(
            "screen.capture",
            Tier::Reversible,
            "Take a screenshot and save it as a picture file (also copied to the clipboard). \
             Whole screen by default, or just the front window.",
            json!({"type": "object", "properties": {
                "window_only": {"type": "boolean", "description": "capture only the front window"}
            }}),
            &[
                "take a screenshot",
                "capture my screen",
                "screenshot this window",
                "save a screenshot",
            ],
        );
        s.timeout_ms = 15_000;
        Self(s)
    }
}

#[async_trait]
impl Tool for ScreenCapture {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn call(&self, args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        let window = args["window_only"].as_bool().unwrap_or(false);
        let path = pictures_dir().join(format!("screenshot-{}.png", stamp()));
        if ctx.dry_run {
            return Ok(ToolOutput::text(format!(
                "Would save a screenshot to {}.",
                path.display()
            )));
        }
        let v = request(json!({
            "cmd": "screenshot", "mode": if window { "window" } else { "screen" },
            "path": path_str(&path), "clipboard": true
        }))
        .await?;
        Ok(ToolOutput {
            summary: format!(
                "Saved a screenshot of {} to {} (also on the clipboard).",
                v["of"].as_str().unwrap_or("the screen"),
                path.display()
            ),
            data: json!({ "path": path_str(&path), "width": v["width"], "height": v["height"] }),
            ..ToolOutput::text("")
        })
    }
}

// ---------------------------------------------------------------- camera photo

pub struct CameraCapture(ToolSpec);
impl CameraCapture {
    pub fn new() -> Self {
        let mut s = spec(
            "camera.capture",
            // The camera sees the user and their surroundings: ask before using it.
            Tier::Sensitive,
            "Take a photo with the webcam and save it as a picture file. The camera light turns \
             on briefly. Use vision.look instead to ask what the camera sees.",
            json!({"type": "object", "properties": {}}),
            &[
                "take a photo",
                "take a picture",
                "take a selfie",
                "capture an image with the camera",
            ],
        );
        s.timeout_ms = 30_000;
        Self(s)
    }
}

#[async_trait]
impl Tool for CameraCapture {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn call(&self, _: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        let path = pictures_dir().join(format!("camera-{}.jpg", stamp()));
        if ctx.dry_run {
            return Ok(ToolOutput::text(format!(
                "Would save a camera photo to {}.",
                path.display()
            )));
        }
        let v = request(json!({"cmd": "camera_capture", "path": path_str(&path), "max_width": 0}))
            .await?;
        Ok(ToolOutput {
            summary: format!("Took a photo and saved it to {}.", path.display()),
            data: json!({ "path": path_str(&path), "width": v["width"], "height": v["height"] }),
            ..ToolOutput::text("")
        })
    }
}

// ---------------------------------------------------------------- look

pub struct VisionLook(ToolSpec);
impl VisionLook {
    pub fn new() -> Self {
        let mut s = spec(
            "vision.look",
            Tier::Sensitive,
            "Look through the webcam, at the whole screen, or at the front window and answer a \
             question about what is visible (people, objects, text, colours, what an app shows). \
             Use it for 'what do you see', 'what am I holding', 'look at this', 'describe my \
             screen'. Nothing is saved.",
            json!({"type": "object", "properties": {
                "source": {"enum": ["camera", "screen", "window"], "description": "where to look; default camera"},
                "question": {"type": "string", "description": "what to find out; default: describe what is visible"}
            }}),
            &[
                "what do you see",
                "what can you see through the camera",
                "look at me",
                "what am I holding",
                "describe my screen",
                "what is in front of the camera",
            ],
        );
        s.timeout_ms = 200_000;
        Self(s)
    }
}

#[async_trait]
impl Tool for VisionLook {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }
    async fn call(&self, args: Value, ctx: &ToolCtx) -> ToolResult<ToolOutput> {
        use base64::Engine as _;
        let source = args["source"].as_str().unwrap_or("camera");
        let question = args["question"]
            .as_str()
            .filter(|q| !q.trim().is_empty())
            .unwrap_or("Describe what you see: the main things, any people and what they are doing, and any readable text.");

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
        let model = pick_vision_model(&installed, configured.as_deref()).ok_or_else(|| {
            ToolError::Failed(format!(
                "I can't look yet: no vision model is installed. Install one in Settings, or run: ollama pull {RECOMMENDED_VISION_MODEL}"
            ))
        })?;
        if ctx.dry_run {
            return Ok(ToolOutput::text(format!(
                "Would look ({source}) with {model}."
            )));
        }

        // Capture to a temp file (scaled down: the model doesn't need more), then delete it.
        let dir = ctx.data_dir.join("captures");
        let file = dir.join(format!("look-{}.jpg", stamp()));
        let _ = std::fs::create_dir_all(&dir);
        let cap = if source == "camera" {
            request(json!({"cmd": "camera_capture", "path": path_str(&file), "max_width": 1024}))
                .await
        } else {
            let mode = if source == "window" {
                "window"
            } else {
                "screen"
            };
            request(json!({"cmd": "screenshot", "mode": mode, "path": path_str(&file), "max_width": 1280})).await
        };
        let result = async {
            cap?;
            let bytes = std::fs::read(&file)
                .map_err(|e| ToolError::Failed(format!("reading the capture: {e}")))?;
            let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
            llm.describe_image(&model, question, &[b64])
                .await
                .map_err(|e| ToolError::Failed(format!("the vision model failed: {e}")))
        }
        .await;
        let _ = std::fs::remove_file(&file); // never keep what the camera or screen showed
        let answer = result?;
        if answer.is_empty() {
            return Err(ToolError::Failed("the vision model gave no answer".into()));
        }
        Ok(ToolOutput {
            summary: answer.clone(),
            data: json!({ "source": source, "model": model, "answer": answer }),
            untrusted: true,
            undo: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_best_installed_vision_model() {
        let inst = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(pick_vision_model(&inst(&["qwen3:8b"]), None), None);
        assert_eq!(
            pick_vision_model(&inst(&["qwen3:8b", "moondream:latest", "gemma3:4b"]), None).unwrap(),
            "gemma3:4b"
        );
        assert_eq!(
            pick_vision_model(
                &inst(&["qwen3-vl:4b-instruct", "qwen3:8b", "gemma3:4b"]),
                None
            )
            .unwrap(),
            "qwen3-vl:4b-instruct"
        );
        assert_eq!(
            pick_vision_model(&inst(&[]), Some("llava:7b")).unwrap(),
            "llava:7b"
        );
    }

    #[test]
    fn tools_have_the_right_tiers_and_are_findable() {
        let r = super::super::registry();
        let tier = |n: &str| r.specs().into_iter().find(|s| s.name == n).unwrap().tier;
        assert_eq!(tier("screen.capture"), Tier::Reversible);
        assert_eq!(tier("camera.capture"), Tier::Sensitive);
        assert_eq!(tier("vision.look"), Tier::Sensitive);
        for (q, tool) in [
            ("take a screenshot", "screen.capture"),
            ("take a photo", "camera.capture"),
            ("what do you see", "vision.look"),
            ("what am I holding", "vision.look"),
        ] {
            let got: Vec<_> = r.retrieve(q, 5).iter().map(|s| s.name.clone()).collect();
            assert!(got.iter().any(|n| n == tool), "{q}: {got:?}");
        }
    }
}

#[cfg(all(test, windows))]
mod live_tests {
    use super::*;

    /// Takes a real screenshot and camera photo, checks the files, deletes them:
    /// `cargo test -p neo-skills live_capture -- --ignored --nocapture`
    #[tokio::test]
    #[ignore]
    async fn live_capture() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = ToolCtx {
            data_dir: dir.path().into(),
            fs_read_roots: vec![],
            dry_run: false,
        };
        for t in [
            Box::new(ScreenCapture::new()) as Box<dyn Tool>,
            Box::new(CameraCapture::new()),
        ] {
            let st = std::time::Instant::now();
            let out = t.call(json!({}), &ctx).await.unwrap();
            let path = out.data["path"].as_str().unwrap().to_string();
            let len = std::fs::metadata(&path).unwrap().len();
            eprintln!(
                "{} ({} ms): {}x{} {} bytes",
                t.spec().name,
                st.elapsed().as_millis(),
                out.data["width"],
                out.data["height"],
                len
            );
            assert!(len > 10_000);
            let _ = std::fs::remove_file(&path);
        }
    }

    /// Looks through the camera and at the screen with the real vision model, prints answers.
    /// `cargo test -p neo-skills live_look -- --ignored --nocapture`
    #[tokio::test]
    #[ignore]
    async fn live_look() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = ToolCtx {
            data_dir: dir.path().into(),
            fs_read_roots: vec![],
            dry_run: false,
        };
        for (source, q) in [
            ("screen", "In one or two sentences, what is on this screen?"),
            (
                "camera",
                "In one or two sentences, what is in this picture? Describe the room and objects.",
            ),
        ] {
            let st = std::time::Instant::now();
            let out = VisionLook::new()
                .call(json!({"source": source, "question": q}), &ctx)
                .await
                .unwrap();
            eprintln!(
                "[{source}] {} ms via {}: {}",
                st.elapsed().as_millis(),
                out.data["model"],
                out.summary
            );
            assert!(out.untrusted);
        }
        let left = std::fs::read_dir(dir.path().join("captures"))
            .map(|d| d.count())
            .unwrap_or(0);
        assert_eq!(left, 0, "captures must be deleted");
    }

    /// Live camera plumbing: two in-memory frames from one open session, then release.
    /// `cargo test -p neo-skills live_camera_frames -- --ignored --nocapture`
    #[tokio::test]
    #[ignore]
    async fn live_camera_frames() {
        use crate::builtin::winhelper;
        let req =
            serde_json::json!({"cmd":"camera_capture","inline":true,"keep":true,"max_width":768});
        let a = winhelper::request(req.clone()).await.unwrap();
        let b = winhelper::request(req).await.unwrap();
        println!(
            "frame1 {}x{} b64={} | frame2 motion={}",
            a["width"],
            a["height"],
            a["b64"].as_str().unwrap().len(),
            b["motion"]
        );
        assert!(a["b64"].as_str().unwrap().len() > 1000);
        let c = winhelper::request(serde_json::json!({"cmd":"camera_capture","close":true}))
            .await
            .unwrap();
        assert_eq!(c["closed"], true);
    }

    /// Dev aid: save one frame to NEO_FRAME_OUT and print descriptions from several prompts.
    /// `NEO_FRAME_OUT=<file.jpg> cargo test -p neo-skills live_prompts -- --ignored --nocapture`
    #[tokio::test]
    #[ignore]
    async fn live_prompts() {
        use crate::builtin::winhelper;
        let out = std::env::var("NEO_FRAME_OUT").unwrap();
        let v = winhelper::request(
            serde_json::json!({"cmd":"camera_capture","inline":true,"max_width":1024}),
        )
        .await
        .unwrap();
        let b64 = v["b64"].as_str().unwrap().to_string();
        use base64::Engine;
        std::fs::write(
            &out,
            base64::engine::general_purpose::STANDARD
                .decode(&b64)
                .unwrap(),
        )
        .unwrap();
        let llm = neo_llm::OllamaLlm::new(
            "http://127.0.0.1:11434",
            "30m",
            std::time::Duration::from_secs(5),
        );
        for p in [OLD_PROMPT, crate::builtin::capture::LIVE_CAMERA_PROMPT] {
            for _ in 0..2 {
                println!(
                    "--- {}\n{}",
                    &p[..30],
                    llm.describe_image("qwen3-vl:4b-instruct", p, std::slice::from_ref(&b64))
                        .await
                        .unwrap()
                );
            }
        }
    }
    const OLD_PROMPT: &str = "Describe what the camera shows right now in two short sentences: the people and what they are doing or holding, the objects, and any readable text.";
}
