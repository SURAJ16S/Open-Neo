//! "Is everything running perfectly?": one pass over everything Neo depends on, with a plain
//! sentence for each result and, where the user can fix it, a button that does it (or opens the
//! right Windows Settings page). Windows privacy switches can only be changed by the user.

use std::time::{Duration, Instant};

use neo_core::NeoConfig;
use neo_skills::builtin::{winhelper, winperm};
use serde::Serialize;
use serde_json::json;

#[derive(Debug, Clone, Serialize)]
pub struct Fix {
    pub label: String,
    /// "open" (a Windows Settings page), "start_ollama" or "pull_model".
    pub kind: String,
    pub target: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Check {
    pub id: &'static str,
    pub name: &'static str,
    /// "ok", "warn" or "fail".
    pub status: &'static str,
    pub detail: String,
    pub fix: Option<Fix>,
}

/// What the running app knows that the checkup can't discover itself.
#[derive(Debug, Clone, Default)]
pub struct Env {
    pub mic: Option<String>,
    pub speakers: Option<String>,
    pub audio_error: Option<String>,
    pub stt: Option<String>,
    pub tts: Option<String>,
    pub actions: bool,
    pub interrupt: bool,
    pub wake_phrase: String,
}

fn check(
    id: &'static str,
    name: &'static str,
    status: &'static str,
    detail: impl Into<String>,
) -> Check {
    Check {
        id,
        name,
        status,
        detail: detail.into(),
        fix: None,
    }
}

fn open_fix(label: &str, page: &str) -> Option<Fix> {
    Some(Fix {
        label: label.into(),
        kind: "open".into(),
        target: page.into(),
    })
}

fn with_fix(mut c: Check, fix: Option<Fix>) -> Check {
    c.fix = fix;
    c
}

pub async fn run(cfg: &NeoConfig, env: &Env) -> Vec<Check> {
    let mut out = Vec::new();

    // ---- language model
    let models =
        tokio::time::timeout(Duration::from_secs(4), crate::ollama(cfg).list_models()).await;
    match &models {
        Ok(Ok(list)) => {
            out.push(check(
                "ollama",
                "Language model server",
                "ok",
                format!("Ollama is running ({} models)", list.len()),
            ));
            let has = |m: &str| {
                list.iter().any(|x| {
                    x == m
                        || x.strip_suffix(":latest") == Some(m)
                        || x.starts_with(&format!("{m}-"))
                })
            };
            let fast = &cfg.llm.fast_model;
            out.push(if has(fast) {
                check(
                    "model_fast",
                    "Fast model",
                    "ok",
                    format!("{fast} is installed"),
                )
            } else {
                check(
                    "model_fast",
                    "Fast model",
                    "fail",
                    format!("{fast} is not installed. Install it with: ollama pull {fast}"),
                )
            });
            let main = &cfg.llm.main_model;
            out.push(if has(main) {
                check("model_main", "Main model", "ok", format!("{main} is installed"))
            } else {
                check("model_main", "Main model", "warn", format!("{main} is not installed, so harder questions use the fast model. Install it with: ollama pull {main}"))
            });
        }
        _ => out.push(with_fix(
            check(
                "ollama",
                "Language model server",
                "fail",
                "Ollama isn't running, so Neo can't think or answer. Start it.",
            ),
            Some(Fix {
                label: "Start Ollama".into(),
                kind: "start_ollama".into(),
                target: String::new(),
            }),
        )),
    }

    // ---- vision (camera and screen pictures)
    if let Ok(Ok(list)) = &models {
        let configured = std::fs::read_to_string(cfg.data_dir.join("settings.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
            .and_then(|v| v["vision_model"].as_str().map(str::to_string));
        out.push(
            match neo_skills::builtin::capture::pick_vision_model(list, configured.as_deref()) {
                Some(m) => check("vision", "Seeing (camera and screen)", "ok", format!("{m} will describe what the camera or screen shows")),
                None => with_fix(
                    check("vision", "Seeing (camera and screen)", "warn", format!("No vision model is installed, so Neo can't say what the camera or screen shows yet (screenshots and photos still work). Install {} (about 3.3 GB, runs offline).", neo_skills::builtin::capture::RECOMMENDED_VISION_MODEL)),
                    Some(Fix { label: "Install vision model".into(), kind: "pull_model".into(), target: neo_skills::builtin::capture::RECOMMENDED_VISION_MODEL.into() }),
                ),
            },
        );
    }

    // ---- hearing and speaking
    match (&env.stt, &env.tts) {
        (Some(stt), Some(tts)) => {
            out.push(if stt.starts_with("whisper") {
                check("stt", "Understanding speech", "ok", format!("Using {stt}"))
            } else {
                check("stt", "Understanding speech", "warn", format!("Using {stt}: the basic Windows recognizer mishears a lot. Put the Whisper model in {}", crate::models_dir(cfg).display()))
            });
            out.push(if tts.starts_with("kokoro") {
                check("tts", "Neo's voice", "ok", format!("Using {tts}"))
            } else {
                check(
                    "tts",
                    "Neo's voice",
                    "warn",
                    format!("Using {tts} (Kokoro isn't available, so this is the backup voice)"),
                )
            });
        }
        _ => out.push(check(
            "stt",
            "Speech engines",
            "warn",
            "Still starting, or they failed to start. Check again in a few seconds.",
        )),
    }

    // ---- devices and Windows permissions
    match (&env.mic, &env.audio_error) {
        (Some(m), _) => out.push(check("mic", "Microphone", "ok", m.clone())),
        (None, e) => out.push(with_fix(
            check(
                "mic",
                "Microphone",
                "fail",
                format!(
                    "No microphone could be opened{}",
                    e.as_ref().map(|e| format!(": {e}")).unwrap_or_default()
                ),
            ),
            open_fix("Open sound settings", "ms-settings:sound"),
        )),
    }
    match env.speakers.as_deref() {
        Some(s) => out.push(check("speakers", "Speakers", "ok", s)),
        None => out.push(with_fix(
            check("speakers", "Speakers", "fail", "No speaker could be opened"),
            open_fix("Open sound settings", "ms-settings:sound"),
        )),
    }
    let (mic_ok, cam_ok, cam_app) = tokio::task::spawn_blocking(|| {
        (
            winperm::privacy_allowed("microphone"),
            winperm::privacy_allowed("webcam"),
            winperm::app_privacy("webcam", "WindowsCamera"),
        )
    })
    .await
    .unwrap_or((None, None, None));
    out.push(match mic_ok {
        Some(true) => check("mic_permission", "Windows microphone permission", "ok", "Windows lets apps use the microphone"),
        Some(false) => with_fix(
            check("mic_permission", "Windows microphone permission", "fail", "Windows is blocking microphone access, so Neo hears silence. Turn on “Microphone access”, “Let apps access your microphone” and “Let desktop apps access your microphone”."),
            open_fix("Open microphone privacy", "ms-settings:privacy-microphone"),
        ),
        None => check("mic_permission", "Windows microphone permission", "warn", "Couldn't read this Windows setting"),
    });

    // ---- camera
    let cameras = winhelper::request(json!({"cmd": "camera"})).await.ok();
    let names: Vec<String> = cameras
        .as_ref()
        .and_then(|v| v["devices"].as_array())
        .map(|a| {
            a.iter()
                .filter_map(|d| d["name"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    out.push(if names.is_empty() {
        check("camera", "Camera", "warn", "Windows doesn't list a camera. If your laptop has one, check Device Manager > Cameras.")
    } else {
        check("camera", "Camera", "ok", names.join(", "))
    });
    out.push(match (cam_ok, cam_app.as_deref()) {
        (Some(false), _) => with_fix(
            check("camera_permission", "Windows camera permission", "fail", "Windows is blocking camera access, so the Camera app shows no picture. Turn on “Camera access” and “Let apps access your camera”."),
            open_fix("Open camera privacy", "ms-settings:privacy-webcam"),
        ),
        (_, Some("Deny")) => with_fix(
            check("camera_permission", "Windows camera permission", "fail", "The Camera app itself is blocked from the camera. Turn it on in the list of apps."),
            open_fix("Open camera privacy", "ms-settings:privacy-webcam"),
        ),
        (Some(true), _) => check("camera_permission", "Windows camera permission", "ok", "Windows allows the camera. If the Camera app still says it has no permission, look for a camera privacy shutter or Fn key on your laptop, and close other apps that use the camera."),
        (None, _) => check("camera_permission", "Windows camera permission", "warn", "Couldn't read this Windows setting"),
    });

    // ---- Windows helper (screen, volume, media, windows)
    let t = Instant::now();
    match winhelper::request(json!({"cmd": "volume", "action": "get"})).await {
        Ok(v) => {
            out.push(check(
                "helper",
                "PC control helper",
                "ok",
                format!("Working (answered in {} ms)", t.elapsed().as_millis()),
            ));
            let detail = if v["muted"] == true {
                format!("Muted (level {}%)", v["level"])
            } else {
                format!("{}%", v["level"])
            };
            out.push(check("volume", "Reading the volume", "ok", detail));
        }
        Err(e) => out.push(check(
            "helper",
            "PC control helper",
            "fail",
            format!(
                "Not working: {e}. Pause, volume, windows and screen reading need it. Restart Neo."
            ),
        )),
    }

    // ---- Neo's own switches
    out.push(check(
        "actions",
        "Actions",
        "ok",
        if env.actions {
            "On: Neo can open apps, change the volume, and so on (risky steps still ask you)"
        } else {
            "Off: Neo only answers and reads things"
        },
    ));
    out.push(check(
        "wake",
        "Wake word",
        "ok",
        if env.wake_phrase.is_empty() {
            "Off: Neo always listens".to_string()
        } else {
            format!("Say “{}” to wake Neo", env.wake_phrase)
        },
    ));
    out.push(check(
        "echo",
        "Hearing itself",
        "ok",
        if env.interrupt {
            "You can talk over Neo. Use headphones, or Neo may hear itself."
        } else {
            "Neo's mic is muted while it speaks, so it can't hear itself"
        },
    ));
    out
}

/// Do a Fix button's action. Only things the checkup itself offers are accepted.
pub fn apply_fix(kind: &str, target: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const NO_WINDOW: u32 = 0x0800_0000;
        match kind {
            "open"
                if target.starts_with("ms-settings:")
                    && target
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || "-:".contains(c)) =>
            {
                std::process::Command::new("cmd")
                    .args(["/C", "start", "", target])
                    .creation_flags(NO_WINDOW)
                    .spawn()
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            }
            "start_ollama" => std::process::Command::new("ollama")
                .arg("serve")
                .creation_flags(NO_WINDOW | 0x0000_0008) // no window, detached
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .map(|_| ())
                .map_err(|e| format!("couldn't start Ollama: {e}. Is it installed?")),
            // Opens a console window so the user watches the download; only the model Neo
            // recommends can be installed this way.
            "pull_model" if target == neo_skills::builtin::capture::RECOMMENDED_VISION_MODEL => {
                std::process::Command::new("cmd")
                    .args([
                        "/C",
                        "start",
                        "Installing the vision model",
                        "cmd",
                        "/K",
                        "ollama",
                        "pull",
                        target,
                    ])
                    .spawn()
                    .map(|_| ())
                    .map_err(|e| format!("couldn't start the download: {e}"))
            }
            _ => Err("that fix isn't one Neo offers".into()),
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (kind, target);
        Err("fixes are only available on Windows".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_offered_fixes_run() {
        assert!(apply_fix("open", "https://evil.example").is_err());
        assert!(apply_fix("open", "ms-settings:x & calc").is_err());
        assert!(apply_fix("run", "calc").is_err());
        assert!(apply_fix("pull_model", "some/other-model & calc").is_err());
    }
}

#[cfg(all(test, windows))]
mod live_tests {
    use super::*;

    /// Runs the whole checkup on this PC: `cargo test -p neo-app live_checkup -- --ignored --nocapture`
    #[tokio::test]
    #[ignore]
    async fn live_checkup() {
        let cfg = NeoConfig::load(None).unwrap_or_default();
        let env = Env {
            mic: Some("test mic".into()),
            speakers: Some("test speakers".into()),
            stt: Some("whisper (test)".into()),
            tts: Some("kokoro (test)".into()),
            wake_phrase: "hello neo".into(),
            ..Env::default()
        };
        for c in run(&cfg, &env).await {
            eprintln!("[{:4}] {:32} {}", c.status, c.name, c.detail);
        }
    }
}
