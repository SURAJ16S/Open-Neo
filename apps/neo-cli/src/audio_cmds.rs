//! Phase 0 audio checks (master plan §15.2-15.3): list devices, play a tone and measure
//! barge-in flush time, and watch the mic with a live meter and speech start/end events.

use std::io::Write;
use std::time::{Duration, Instant};

use anyhow::Result;
use neo_audio::{
    Analyzer, AnalyzerConfig, EndpointConfig, Endpointer, EnergyVad, Mic, Player, Vad, VadEvent,
    list_devices, sine,
};

pub fn devices() -> Result<()> {
    let (inputs, outputs) = list_devices()?;
    println!("Inputs:");
    for d in inputs {
        println!("  {d}");
    }
    println!("Outputs:");
    for d in outputs {
        println!("  {d}");
    }
    Ok(())
}

/// Play a short tone, then a long one that gets flushed mid-way: the flush-to-silence time
/// is the audio half of MVP story 3 (barge-in stops within 200 ms).
pub fn beep() -> Result<()> {
    let mut p = Player::open_default()?;
    println!("Output: {} @ {} Hz", p.device_name, p.device_hz);
    let hz = p.device_hz;

    print!("Tone (440 Hz, 0.4 s)… ");
    std::io::stdout().flush()?;
    p.push(&fade(sine(440.0, hz, hz as usize * 2 / 5, 0.25)), hz);
    wait_drained(&p, Duration::from_secs(3));
    println!("done");

    print!("Barge-in test: 3 s tone, flushed after 0.5 s… ");
    std::io::stdout().flush()?;
    p.push(&sine(660.0, hz, hz as usize * 3, 0.2), hz);
    std::thread::sleep(Duration::from_millis(500));
    let t = Instant::now();
    p.flush();
    while p.queued() > 0 && t.elapsed() < Duration::from_secs(1) {
        std::thread::sleep(Duration::from_millis(1));
    }
    let ms = t.elapsed().as_secs_f64() * 1000.0;
    // The device keeps playing what it already pulled from us: one callback period.
    println!(
        "queue empty in {ms:.1} ms (+ one device buffer, typically 10-20 ms) {}",
        if ms < 200.0 {
            "✓ < 200 ms"
        } else {
            "✗ over budget"
        }
    );
    Ok(())
}

fn fade(mut s: Vec<f32>) -> Vec<f32> {
    let n = (s.len() / 20).max(1);
    let len = s.len();
    for i in 0..n {
        let g = i as f32 / n as f32;
        s[i] *= g;
        s[len - 1 - i] *= g;
    }
    s
}

fn wait_drained(p: &Player, max: Duration) {
    let t = Instant::now();
    while p.queued() > 0 && t.elapsed() < max {
        std::thread::sleep(Duration::from_millis(10));
    }
    std::thread::sleep(Duration::from_millis(80));
}

const RATE: u32 = 16_000;
const FRAME: usize = 320; // 20 ms

/// Live microphone meter with VAD events for `secs` seconds.
pub fn mic(secs: u64) -> Result<()> {
    let mut mic = Mic::open_default(RATE)?;
    println!(
        "Input: {} @ {} Hz → 16 kHz mono. Speak; Ctrl+C to quit early.",
        mic.device_name, mic.device_hz
    );
    let mut vad = EnergyVad::default();
    let mut ep = Endpointer::new(EndpointConfig::default());
    let mut analyzer = Analyzer::new(AnalyzerConfig {
        frame_ms: 20.0,
        ..AnalyzerConfig::default()
    });
    let mut pending: Vec<f32> = Vec::new();
    let mut window: Vec<f32> = vec![0.0; 512];
    let start = Instant::now();
    let mut utterances = 0;
    let mut drops = 0;
    while start.elapsed() < Duration::from_secs(secs) {
        std::thread::sleep(Duration::from_millis(10));
        mic.read(&mut pending);
        drops += mic.take_overflow() as u32;
        let mut consumed = 0;
        while pending.len() - consumed >= FRAME {
            let frame = &pending[consumed..consumed + FRAME];
            consumed += FRAME;
            window.drain(..FRAME);
            window.extend_from_slice(frame);
            let prob = vad.speech_prob(frame);
            let f = analyzer.process(&window);
            match ep.push(prob) {
                Some(VadEvent::SpeechStart { ms }) => {
                    println!("\r\x1b[K  speech start @ {:.2} s", ms as f64 / 1000.0)
                }
                Some(VadEvent::SpeechEnd { ms }) => {
                    utterances += 1;
                    println!("\r\x1b[K  end of turn  @ {:.2} s", ms as f64 / 1000.0);
                }
                None => {}
            }
            print!(
                "\r\x1b[K  {} {} {:>5.1} dB  p={prob:.2}",
                if ep.in_speech() { "●" } else { "○" },
                spark(&f.bands),
                20.0 * f.rms.max(1e-6).log10()
            );
            std::io::stdout().flush()?;
        }
        pending.drain(..consumed);
    }
    println!(
        "\r\x1b[K{utterances} utterance(s) in {secs} s{}",
        if drops > 0 {
            format!(", {drops} buffer overflow(s)")
        } else {
            String::new()
        }
    );
    Ok(())
}

/// 64 bands → 32-char sparkline.
fn spark(bands: &[u8; 64]) -> String {
    const BARS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    bands
        .chunks(2)
        .map(|c| BARS[(c[0].max(c[1]) as usize * 8 / 256).min(7)])
        .collect()
}
