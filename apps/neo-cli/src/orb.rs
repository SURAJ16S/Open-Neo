//! `neo --orb`: serve the orb page (ui/orb) on 127.0.0.1 and stream live `AudioMeter`
//! frames to it over Server-Sent Events at ~62 Hz (master plan §23.1).
//!
//! The desktop app (`apps/neo-desktop`) loads the same page and feeds it over a Tauri
//! channel instead; this server stays as the browser/dev path.
//!
//! Endpoints: `GET /` page · `GET /meter` SSE stream (hex-encoded 149-byte frames) ·
//! `POST /say` plays a synthetic voice (exercises the speaking state with real output audio) ·
//! `POST /think` shows the thinking state for a moment.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result};
use neo_audio::live::{LiveMeter, MeterBytes};
use neo_core::AudioMeter;

const PAGE: &str = include_str!("../../../ui/orb/index.html");

/// Debug builds re-read the page from disk on every load so visual tweaks need only a browser
/// refresh; release builds always serve the embedded copy.
fn page() -> std::borrow::Cow<'static, str> {
    #[cfg(debug_assertions)]
    if let Ok(s) = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../ui/orb/index.html"
    )) {
        return s.into();
    }
    PAGE.into()
}

type Latest = Arc<Mutex<(u64, MeterBytes)>>;

pub fn run(port: u16) -> Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", port))
        .with_context(|| format!("binding 127.0.0.1:{port}"))?;
    let latest: Latest = Arc::new(Mutex::new((0, [0; AudioMeter::WIRE_SIZE])));
    let live = {
        let latest = latest.clone();
        let mut seq = 0u64;
        LiveMeter::start(move |bytes| {
            seq += 1;
            *latest.lock().unwrap() = (seq, *bytes);
        })?
    };
    println!(
        "Mic: {} · Speakers: {}",
        live.mic_name,
        live.speaker_name.as_deref().unwrap_or("none")
    );
    println!("Orb: http://127.0.0.1:{port}/  (local only; Ctrl+C to stop)");
    let live = Arc::new(live);
    std::thread::scope(|s| {
        for conn in listener.incoming().flatten() {
            let (latest, live) = (latest.clone(), live.clone());
            s.spawn(move || {
                let _ = serve(conn, &latest, &live);
            });
        }
    });
    Ok(())
}

fn serve(mut conn: TcpStream, latest: &Latest, live: &LiveMeter) -> std::io::Result<()> {
    conn.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut req = Vec::with_capacity(1024);
    let mut buf = [0u8; 1024];
    while !req.windows(4).any(|w| w == b"\r\n\r\n") && req.len() < 16 * 1024 {
        let n = conn.read(&mut buf)?;
        if n == 0 {
            return Ok(());
        }
        req.extend_from_slice(&buf[..n]);
    }
    let line = String::from_utf8_lossy(&req);
    let mut parts = line.split_whitespace();
    let (method, path) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let path = path.split('?').next().unwrap_or("");
    match (method, path) {
        ("GET", "/") | ("GET", "/index.html") => {
            let page = page();
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
                page.len()
            );
            conn.write_all(head.as_bytes())?;
            conn.write_all(page.as_bytes())
        }
        ("GET", "/meter") => {
            conn.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-store\r\nConnection: keep-alive\r\n\r\n")?;
            let mut seen = 0;
            let mut hex = String::with_capacity(AudioMeter::WIRE_SIZE * 2 + 8);
            loop {
                let (seq, bytes) = *latest.lock().unwrap();
                if seq != seen {
                    seen = seq;
                    hex.clear();
                    hex.push_str("data: ");
                    for b in bytes {
                        hex.push_str(&format!("{b:02x}"));
                    }
                    hex.push_str("\n\n");
                    conn.write_all(hex.as_bytes())?; // errors end the stream when the page closes
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        ("POST", "/say") => {
            live.say();
            conn.write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
        }
        ("POST", "/think") => {
            live.think();
            conn.write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
        }
        _ => conn
            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_is_embedded_and_matches_wire_size() {
        assert!(PAGE.contains("webgl2"));
        assert!(PAGE.contains("const WIRE = 4 + 1 + 16 + 64 + 64;"));
        assert_eq!(AudioMeter::WIRE_SIZE, 4 + 1 + 16 + 64 + 64);
    }
}
