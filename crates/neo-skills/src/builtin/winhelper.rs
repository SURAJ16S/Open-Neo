//! One long-lived PowerShell process (`win_helper.ps1`) for everything that needs Windows APIs:
//! screen text, media keys, volume, windows, system status, clipboard. Starting PowerShell and
//! compiling its helpers costs ~1.5 s, so it starts with Neo and stays; a request is ~40-600 ms.
//! Requests are JSON lines; each answer echoes the request id, so a late answer to a request
//! that timed out is skipped instead of being taken as the next one's.

use serde_json::Value;

use crate::{ToolError, ToolResult};

#[cfg(windows)]
mod imp {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::process::{Child, ChildStdin, ChildStdout};

    const SCRIPT: &str = include_str!("win_helper.ps1");

    pub struct Helper {
        _child: Child,
        stdin: ChildStdin,
        stdout: BufReader<ChildStdout>,
    }

    pub static HELPER: tokio::sync::Mutex<Option<Helper>> = tokio::sync::Mutex::const_new(None);
    static NEXT_ID: AtomicU64 = AtomicU64::new(1);

    /// The script goes to a file in the user's temp folder, named by its content so a new build
    /// never runs an old copy. (An environment variable tops out at 32,767 characters and this
    /// script is longer.) UTF-8 with a byte-order mark, which Windows PowerShell 5.1 needs.
    fn script_file() -> std::io::Result<std::path::PathBuf> {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        SCRIPT.hash(&mut h);
        let path = std::env::temp_dir().join(format!("neo-win-helper-{:016x}.ps1", h.finish()));
        let want = format!("\u{feff}{SCRIPT}");
        if std::fs::read_to_string(&path).ok().as_deref() != Some(want.as_str()) {
            std::fs::write(&path, want)?;
        }
        Ok(path)
    }

    pub async fn start() -> ToolResult<Helper> {
        let fail = |e: std::io::Error| ToolError::Failed(format!("Windows helper: {e}"));
        let script = script_file().map_err(fail)?;
        let mut child = tokio::process::Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Sta", // clipboard and camera capture need a single-threaded apartment
                "-ExecutionPolicy",
                "Bypass",
                "-File",
            ])
            .arg(&script)
            // Neo's own windows are never read or touched.
            // Process ids already in the variable are left alone too (the live tests list the
            // user's programs there).
            .env("NEO_SCREEN_SKIP", {
                let own = std::process::id().to_string();
                match std::env::var("NEO_SCREEN_SKIP") {
                    Ok(more) if !more.is_empty() => format!("{own},{more}"),
                    _ => own,
                }
            })
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
            .spawn()
            .map_err(fail)?;
        let stdin = child.stdin.take().expect("piped");
        let mut stdout = BufReader::new(child.stdout.take().expect("piped"));
        let mut line = String::new();
        stdout.read_line(&mut line).await.map_err(fail)?;
        if line.trim() != "READY" {
            return Err(ToolError::Failed(format!(
                "Windows helper didn't start: {}",
                line.trim()
            )));
        }
        Ok(Helper {
            _child: child,
            stdin,
            stdout,
        })
    }

    /// PowerShell reads its input in the old console alphabet, which garbles "é", "₹" or Hindi.
    /// Written as \uXXXX they arrive intact (outside ASCII, JSON has letters only inside strings).
    fn ascii(json: &str) -> String {
        let mut out = String::with_capacity(json.len());
        for c in json.chars() {
            if c.is_ascii() {
                out.push(c);
            } else {
                for u in c.encode_utf16(&mut [0; 2]) {
                    out += &format!("\\u{u:04x}");
                }
            }
        }
        out
    }

    #[test]
    fn every_alphabet_survives() {
        let v = serde_json::json!({ "text": "é ₹ नमस्ते 😀 “x” \n" });
        let s = ascii(&v.to_string());
        assert!(s.is_ascii());
        assert_eq!(serde_json::from_str::<Value>(&s).unwrap(), v);
    }

    pub async fn request(mut req: Value) -> ToolResult<Value> {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        req["id"] = id.into();
        let line_out = ascii(&format!("{req}\n"));
        let mut slot = HELPER.lock().await;
        for attempt in 0..2 {
            if slot.is_none() {
                *slot = Some(start().await?);
            }
            let h = slot.as_mut().expect("started");
            let sent = h.stdin.write_all(line_out.as_bytes()).await.is_ok()
                && h.stdin.flush().await.is_ok();
            let mut answer = None;
            if sent {
                let mut line = String::new();
                loop {
                    line.clear();
                    match h.stdout.read_line(&mut line).await {
                        Ok(n) if n > 0 => {
                            let v: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
                            if v["id"] == id {
                                answer = Some(v);
                                break;
                            }
                            // An answer to an earlier, abandoned request: skip it.
                        }
                        _ => break,
                    }
                }
            }
            let Some(v) = answer else {
                *slot = None; // the helper died: start a fresh one and retry once
                if attempt == 0 {
                    continue;
                }
                return Err(ToolError::Failed("Windows helper stopped".into()));
            };
            if v["ok"] != true {
                return Err(ToolError::Failed(
                    v["error"]
                        .as_str()
                        .unwrap_or("Windows helper failed")
                        .into(),
                ));
            }
            return Ok(v);
        }
        unreachable!()
    }
}

/// Send one request to the helper (starting it if needed).
pub async fn request(req: Value) -> ToolResult<Value> {
    #[cfg(windows)]
    return imp::request(req).await;
    #[cfg(not(windows))]
    {
        let _ = req;
        Err(ToolError::Failed("this needs Windows for now".into()))
    }
}

/// Start the helper ahead of the first request (Neo calls this at start-up).
pub async fn warm() {
    #[cfg(windows)]
    {
        let mut slot = imp::HELPER.lock().await;
        if slot.is_none() {
            match imp::start().await {
                Ok(h) => *slot = Some(h),
                Err(e) => tracing::warn!("{e}"),
            }
        }
    }
}
