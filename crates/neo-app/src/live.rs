//! Live screen and live camera awareness (both off by default; switches in Settings).
//!
//! - **Live screen:** every few seconds Neo reads the text of the window you're using (UI
//!   Automation, OCR as fallback). No picture is taken or stored.
//! - **Live camera:** Neo keeps the webcam open (the camera light stays on, by design) and looks
//!   at a frame every few seconds. Frames stay in memory, are never written to disk, and are
//!   described by the local vision model only when the scene changed. The camera is released
//!   the moment you switch it off.
//!
//! Both only show Neo's answers what's there; they need the Screen / Camera permission set to
//! "Always allow" in Settings, and pause while Neo is thinking or speaking so they don't slow it.

use std::time::{Duration, Instant};

use neo_core::NeoConfig;
use neo_skills::builtin::capture::pick_vision_model;
use neo_skills::builtin::winhelper;
use neo_skills::{live, permissions};
use serde_json::{Value, json};

const SCREEN_EVERY: Duration = Duration::from_secs(4);
const CAMERA_EVERY: Duration = Duration::from_secs(8);
/// Describe the camera scene at least this often even if nothing moved.
const REDESCRIBE: Duration = Duration::from_secs(60);
/// Frame difference (0-255 average) that counts as "the scene changed".
const MOTION: f64 = 3.0;

fn flag(data_dir: &std::path::Path, key: &str) -> bool {
    std::fs::read_to_string(data_dir.join("settings.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v[key].as_bool())
        .unwrap_or(false)
}

/// Switched on in Settings *and* the matching permission is "Always allow".
fn enabled(data_dir: &std::path::Path, key: &str, group: &str) -> bool {
    let allowed = permissions::GROUPS
        .iter()
        .find(|g| g.id == group)
        .is_some_and(|g| permissions::mode_of(data_dir, g) == permissions::Mode::Allow);
    flag(data_dir, key) && allowed
}

/// Run the watcher for the life of the app. `busy` says Neo is thinking or speaking;
/// `on_change(screen, camera)` reports which watchers are running (for the on-screen indicator).
pub fn spawn(
    cfg: NeoConfig,
    busy: impl Fn() -> bool + Send + 'static,
    on_change: impl Fn(bool, bool) + Send + 'static,
) {
    tokio::spawn(async move {
        let llm = crate::ollama(&cfg);
        let (mut last_screen, mut last_cam) =
            (Instant::now() - SCREEN_EVERY, Instant::now() - CAMERA_EVERY);
        let (mut screen_was, mut cam_was) = (false, false);
        let mut described: Option<(String, Instant)> = None;
        let mut model: Option<(String, Instant)> = None;
        loop {
            tokio::time::sleep(Duration::from_millis(500)).await;
            let screen_on = enabled(&cfg.data_dir, "live_screen", "screen");
            let cam_on = enabled(&cfg.data_dir, "live_camera", "camera");
            if (screen_on, cam_on) != (screen_was, cam_was) {
                on_change(screen_on, cam_on);
            }
            if screen_was && !screen_on {
                live::set_screen(None);
            }
            if cam_was && !cam_on {
                live::set_camera(None);
                described = None;
                let _ = winhelper::request(json!({"cmd": "camera_capture", "close": true})).await;
            }
            (screen_was, cam_was) = (screen_on, cam_on);

            if screen_on && last_screen.elapsed() >= SCREEN_EVERY && !busy() {
                last_screen = Instant::now();
                if let Ok(v) = winhelper::request(json!({"cmd": "screen", "mode": "auto"})).await {
                    let text = v["text"].as_str().unwrap_or_default().trim().to_string();
                    if !text.is_empty() {
                        live::set_screen(Some((
                            v["title"].as_str().unwrap_or("").to_string(),
                            text,
                        )));
                    }
                }
            }

            if cam_on && last_cam.elapsed() >= CAMERA_EVERY && !busy() {
                last_cam = Instant::now();
                let frame = winhelper::request(json!({
                    "cmd": "camera_capture", "inline": true, "keep": true, "max_width": 1024
                }))
                .await;
                let v = match frame {
                    Ok(v) => v,
                    Err(e) => {
                        tracing::warn!("live camera: {e}");
                        last_cam = Instant::now() + Duration::from_secs(30); // back off
                        continue;
                    }
                };
                let moved = v["motion"].as_f64().unwrap_or(255.0) >= MOTION;
                let stale = described
                    .as_ref()
                    .is_none_or(|(_, at)| at.elapsed() >= REDESCRIBE);
                if !(moved || stale) {
                    if let Some((text, _)) = &described {
                        live::set_camera(Some(text.clone())); // unchanged scene: still current
                    }
                    continue;
                }
                if model
                    .as_ref()
                    .is_none_or(|(_, at)| at.elapsed() > Duration::from_secs(120))
                {
                    let installed = llm.list_models().await.unwrap_or_default();
                    let configured = std::fs::read_to_string(cfg.data_dir.join("settings.json"))
                        .ok()
                        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
                        .and_then(|v| v["vision_model"].as_str().map(str::to_string));
                    match pick_vision_model(&installed, configured.as_deref()) {
                        Some(m) => model = Some((m, Instant::now())),
                        None => {
                            tracing::warn!("live camera: no vision model installed");
                            last_cam = Instant::now() + Duration::from_secs(60);
                            continue;
                        }
                    }
                }
                let (m, _) = model.clone().expect("set above");
                let b64 = v["b64"].as_str().unwrap_or_default().to_string();
                let prompt = neo_skills::builtin::capture::LIVE_CAMERA_PROMPT;
                match llm.describe_image(&m, prompt, &[b64]).await {
                    // Switched off while the model was thinking: drop the answer.
                    Ok(_) if !enabled(&cfg.data_dir, "live_camera", "camera") => {}
                    Ok(text) if !text.is_empty() => {
                        live::set_camera(Some(text.clone()));
                        described = Some((text, Instant::now()));
                    }
                    Ok(_) => {}
                    Err(e) => {
                        tracing::warn!("live camera: {e}");
                        last_cam = Instant::now() + Duration::from_secs(30);
                    }
                }
            }
        }
    });
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    /// End to end: both watchers on (scratch data dir), wait for snapshots, read the prompt block.
    /// `cargo test -p neo-app live_modes -- --ignored --nocapture`
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore]
    async fn live_modes() {
        let dir = std::env::temp_dir().join("neo-live-test");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("settings.json"),
            r#"{"live_screen":true,"live_camera":true}"#,
        )
        .unwrap();
        let cfg = NeoConfig {
            data_dir: dir.clone(),
            ..NeoConfig::default()
        };
        spawn(
            cfg,
            || false,
            |s, c| println!("indicator: screen={s} camera={c}"),
        );
        let t = Instant::now();
        let (mut got_screen, mut got_cam) = (false, false);
        while t.elapsed() < Duration::from_secs(120) && !(got_screen && got_cam) {
            tokio::time::sleep(Duration::from_secs(2)).await;
            if let Some(b) = live::prompt_block("what do you see on the screen")
                && !got_screen
                && b.contains("ON THE USER'S SCREEN")
            {
                {
                    got_screen = true;
                    println!(
                        "[{}s] screen: {}",
                        t.elapsed().as_secs(),
                        b.chars().take(300).collect::<String>().replace('\n', " | ")
                    );
                }
            }
            if !got_cam && let Some((age, text)) = live::camera() {
                got_cam = true;
                println!("[{}s] camera ({age}s old): {text}", t.elapsed().as_secs());
            }
        }
        // Switch both off: the snapshots must disappear and the camera be released.
        std::fs::write(
            dir.join("settings.json"),
            r#"{"live_screen":false,"live_camera":false}"#,
        )
        .unwrap();
        tokio::time::sleep(Duration::from_secs(3)).await;
        assert!(
            live::prompt_block("what do you see on the screen, camera").is_none(),
            "snapshots cleared"
        );
        assert!(
            got_screen && got_cam,
            "screen={got_screen} camera={got_cam}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
