//! Neo's system sounds ("earcons") and idle-chatter settings. Every sound is synthesised here
//! (no sound files), short and quiet next to the voice: boot, shutdown, wake, sleep, an action
//! starting / succeeding / failing, a confirmation request, stop, and a whistle.

use std::f32::consts::TAU;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::AudioOut;

pub const RATE: u32 = 24_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sfx {
    Boot,
    Shutdown,
    Wake,
    Sleep,
    ToolStart,
    ToolOk,
    ToolFail,
    Confirm,
    Stop,
    Whistle,
    Alarm,
}

type Registered = (Arc<dyn AudioOut>, Arc<AtomicBool>);
static OUT: Mutex<Option<Registered>> = Mutex::new(None);

/// Settings value ("off" | "rare" | "normal" | "often") to seconds of quiet before Neo chats.
pub fn chatter_level_secs(level: &str) -> u64 {
    match level {
        "rare" => 600,
        "normal" => 240,
        "often" => 120,
        _ => 0,
    }
}

/// The app's speaker and its "sound effects" switch, for the goodbye sound at quit.
pub fn register_out(out: Arc<dyn AudioOut>, enabled: Arc<AtomicBool>) {
    *OUT.lock().unwrap() = Some((out, enabled));
}

/// Play `s` on `out` if the `enabled` switch is on.
pub fn play_on(out: &dyn AudioOut, enabled: &AtomicBool, s: Sfx) {
    if enabled.load(Ordering::Relaxed) {
        out.play(render(s), RATE);
    }
}

/// The shutdown sound, then wait for it to finish (call just before the app exits).
pub fn goodbye() {
    let registered = OUT.lock().unwrap().clone();
    if let Some((out, on)) = registered
        && on.load(Ordering::Relaxed)
    {
        let pcm = render(Sfx::Shutdown);
        let ms = pcm.len() as u64 * 1000 / RATE as u64;
        out.play(pcm, RATE);
        std::thread::sleep(Duration::from_millis(ms + 120));
    }
}

/// The alarm's ring. Asked for by setting the alarm, so the sounds switch doesn't silence it.
pub fn alarm() {
    if let Some((out, _)) = OUT.lock().unwrap().as_ref() {
        out.play(render(Sfx::Alarm), RATE);
    }
}

/// One note: when it starts, its pitch (sweeping f0 to f1), length and loudness.
struct Note {
    at: f32,
    f0: f32,
    f1: f32,
    len: f32,
    amp: f32,
    kind: Kind,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// Glassy bell: inharmonic partials, instant attack, long exponential ring.
    Bell,
    /// Warm pad: a few detuned sines with a slow swell and release.
    Pad,
    /// Plain soft sine blip with a smooth envelope.
    Soft,
    /// Whistle: sine with vibrato and a little breath.
    Whistle,
}

fn n(at: f32, f0: f32, f1: f32, len: f32, amp: f32, kind: Kind) -> Note {
    Note {
        at,
        f0,
        f1,
        len,
        amp,
        kind,
    }
}
fn bell(at: f32, f: f32, len: f32, amp: f32) -> Note {
    n(at, f, f, len, amp, Kind::Bell)
}

fn synth(notes: &[Note], tail: f32) -> Vec<f32> {
    let total = notes.iter().map(|x| x.at + x.len).fold(0.0, f32::max) + tail;
    let mut out = vec![0.0f32; (total * RATE as f32) as usize];
    for x in notes {
        let len_n = (x.len * RATE as f32) as usize;
        let start = (x.at * RATE as f32) as usize;
        let mut ph = [0.0f32; 4];
        let mut seed = 0x9E37_79B9u32 ^ start as u32;
        for i in 0..len_n {
            let t = i as f32 / len_n as f32;
            let secs = i as f32 / RATE as f32;
            let mut f = x.f0 + (x.f1 - x.f0) * t;
            if x.kind == Kind::Whistle {
                f *= 1.0 + 0.012 * (TAU * 6.0 * secs).sin();
            }
            let step = |ph: &mut f32, mult: f32| {
                *ph = (*ph + TAU * f * mult / RATE as f32) % TAU;
                ph.sin()
            };
            let (sample, env) = match x.kind {
                Kind::Bell => {
                    // Partial ratios of a struck bar: bright at first, purer as it rings out.
                    let s = step(&mut ph[0], 1.0)
                        + 0.5 * step(&mut ph[1], 2.76) * (-9.0 * t).exp()
                        + 0.25 * step(&mut ph[2], 5.4) * (-16.0 * t).exp()
                        + 0.3 * step(&mut ph[3], 2.0);
                    (s * 0.55, (t * 200.0).min(1.0) * (-5.0 * t).exp())
                }
                Kind::Pad => {
                    let s = step(&mut ph[0], 1.0)
                        + 0.6 * step(&mut ph[1], 1.004)
                        + 0.4 * step(&mut ph[2], 0.5);
                    let env = (t * 3.0).min(1.0).powi(2) * (1.0 - t).powi(2).max(0.0);
                    (s * 0.4, env)
                }
                Kind::Soft => (
                    step(&mut ph[0], 1.0),
                    (t * 60.0).min(1.0) * (1.0 - t).powi(2),
                ),
                Kind::Whistle => {
                    seed ^= seed << 13;
                    seed ^= seed >> 17;
                    seed ^= seed << 5;
                    let breath = (seed as f32 / u32::MAX as f32 - 0.5) * 0.05;
                    let s = step(&mut ph[0], 1.0) + 0.05 * step(&mut ph[1], 2.0) + breath;
                    (s, (t * 30.0).min(1.0) * (1.0 - t).powf(0.6))
                }
            };
            if let Some(o) = out.get_mut(start + i) {
                *o += sample * env * x.amp;
            }
        }
    }
    out
}

/// A small room: four comb filters into two all-passes, mixed in softly. Gives the sounds
/// depth and a smooth tail instead of a dry electronic beep.
fn room(dry: &[f32], wet: f32) -> Vec<f32> {
    let comb_delays = [593usize, 701, 809, 929];
    let mut wet_sum = vec![0.0f32; dry.len()];
    for d in comb_delays {
        let mut buf = vec![0.0f32; d];
        let mut i = 0;
        for (k, x) in dry.iter().enumerate() {
            let y = buf[i];
            buf[i] = x + y * 0.80;
            wet_sum[k] += y;
            i = (i + 1) % d;
        }
    }
    for (d, g) in [(225usize, 0.7f32), (56, 0.7)] {
        let mut buf = vec![0.0f32; d];
        let mut i = 0;
        for w in wet_sum.iter_mut() {
            let b = buf[i];
            let v = *w + g * b;
            buf[i] = v;
            *w = b - g * v;
            i = (i + 1) % d;
        }
    }
    // Gentle low-pass on the tail so it never sounds harsh.
    let mut lp = 0.0f32;
    dry.iter()
        .zip(&wet_sum)
        .map(|(d, w)| {
            lp += 0.35 * (w - lp);
            d + wet * lp * 0.25
        })
        .collect()
}

/// Reverb, fade the very ends, and set the loudness (peak) of the finished sound.
fn finish(notes: &[Note], tail: f32, wet: f32, peak: f32) -> Vec<f32> {
    let mut out = room(&synth(notes, tail), wet);
    let top = out.iter().fold(0.0f32, |a, x| a.max(x.abs())).max(1e-6);
    let (fade_in, fade_out) = (
        (RATE as f32 * 0.006) as usize,
        (RATE as f32 * 0.04) as usize,
    );
    let len = out.len();
    for (i, s) in out.iter_mut().enumerate() {
        let edge = (i as f32 / fade_in as f32)
            .min((len - 1 - i) as f32 / fade_out as f32)
            .min(1.0);
        *s *= peak / top * edge;
    }
    out
}

pub fn render(s: Sfx) -> Vec<f32> {
    // Notes are in a pentatonic A major set so everything sounds good together.
    const A3: f32 = 220.0;
    const E4: f32 = 329.6;
    const A4: f32 = 440.0;
    const CS5: f32 = 554.4;
    const E5: f32 = 659.3;
    const FS5: f32 = 740.0;
    const A5: f32 = 880.0;
    const CS6: f32 = 1108.7;
    const E6: f32 = 1318.5;
    match s {
        // Systems coming online: a low pad swells, then a bright bell arpeggio climbs and rings.
        Sfx::Boot => finish(
            &[
                n(0.0, A3, A3 * 1.5, 1.5, 0.55, Kind::Pad),
                n(0.15, E4, E4 * 1.5, 1.3, 0.35, Kind::Pad),
                bell(0.35, A4, 0.9, 0.55),
                bell(0.50, CS5, 0.9, 0.55),
                bell(0.65, E5, 1.0, 0.6),
                bell(0.80, A5, 1.2, 0.65),
                bell(0.95, E6, 1.0, 0.5),
            ],
            0.5,
            1.0,
            0.5,
        ),
        // Powering down: the arpeggio falls and the pad sinks away.
        Sfx::Shutdown => finish(
            &[
                bell(0.0, E6, 0.8, 0.5),
                bell(0.14, A5, 0.8, 0.55),
                bell(0.28, E5, 0.9, 0.55),
                bell(0.42, A4, 1.2, 0.6),
                n(0.2, A3 * 1.5, A3 * 0.5, 1.1, 0.5, Kind::Pad),
            ],
            0.5,
            1.0,
            0.45,
        ),
        // Two warm notes rising: "I'm here".
        Sfx::Wake => finish(
            &[bell(0.0, E5, 0.7, 0.5), bell(0.11, A5, 1.0, 0.6)],
            0.5,
            0.9,
            0.4,
        ),
        Sfx::Sleep => finish(
            &[
                bell(0.0, A5, 0.7, 0.5),
                bell(0.13, E5, 0.8, 0.5),
                bell(0.28, A4, 1.1, 0.55),
            ],
            0.5,
            0.9,
            0.35,
        ),
        // A tiny, soft tick.
        Sfx::ToolStart => finish(
            &[n(0.0, 1500.0, 1500.0, 0.05, 0.6, Kind::Soft)],
            0.15,
            0.4,
            0.16,
        ),
        Sfx::ToolOk => finish(
            &[bell(0.0, A5, 0.5, 0.5), bell(0.08, CS6, 0.8, 0.5)],
            0.3,
            0.7,
            0.3,
        ),
        // Low, soft, falling: "no" without a harsh buzz.
        Sfx::ToolFail => finish(
            &[
                n(0.0, 220.0, 150.0, 0.22, 0.8, Kind::Soft),
                n(0.18, 196.0, 120.0, 0.3, 0.8, Kind::Soft),
            ],
            0.3,
            0.5,
            0.32,
        ),
        // A question: two bells, the second higher, echoed.
        Sfx::Confirm => finish(
            &[
                bell(0.0, E5, 0.6, 0.5),
                bell(0.16, FS5 * 1.2, 0.9, 0.55),
                bell(0.42, FS5 * 1.2, 0.6, 0.2),
            ],
            0.4,
            0.9,
            0.33,
        ),
        Sfx::Stop => finish(
            &[n(0.0, 700.0, 320.0, 0.12, 0.8, Kind::Soft)],
            0.2,
            0.4,
            0.3,
        ),
        // Three rising calls, clear but not harsh.
        Sfx::Alarm => finish(
            &[
                bell(0.0, A5, 0.4, 0.6),
                bell(0.14, CS6, 0.4, 0.6),
                bell(0.28, E6, 0.6, 0.7),
                bell(0.8, A5, 0.4, 0.6),
                bell(0.94, CS6, 0.4, 0.6),
                bell(1.08, E6, 0.6, 0.7),
                bell(1.6, A5, 0.4, 0.6),
                bell(1.74, CS6, 0.4, 0.6),
                bell(1.88, E6, 0.7, 0.7),
            ],
            0.3,
            0.6,
            0.6,
        ),
        // Up-slide, short hold, down-slide: a casual two-part whistle.
        Sfx::Whistle => finish(
            &[
                n(0.00, 1300.0, 2300.0, 0.32, 0.9, Kind::Whistle),
                n(0.36, 2300.0, 2250.0, 0.10, 0.8, Kind::Whistle),
                n(0.50, 2100.0, 1400.0, 0.34, 0.9, Kind::Whistle),
            ],
            0.25,
            0.5,
            0.3,
        ),
    }
}

/// Play a sound for the Settings "Preview" buttons, whether or not sounds are switched on.
pub fn preview(name: &str) -> bool {
    let s = match name {
        "boot" => Sfx::Boot,
        "shutdown" => Sfx::Shutdown,
        "wake" => Sfx::Wake,
        "sleep" => Sfx::Sleep,
        "done" => Sfx::ToolOk,
        "error" => Sfx::ToolFail,
        "confirm" => Sfx::Confirm,
        "stop" => Sfx::Stop,
        "whistle" => Sfx::Whistle,
        "alarm" => Sfx::Alarm,
        _ => return false,
    };
    match OUT.lock().unwrap().as_ref() {
        Some((out, _)) => {
            out.play(render(s), RATE);
            true
        }
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Sfx; 11] = [
        Sfx::Boot,
        Sfx::Shutdown,
        Sfx::Wake,
        Sfx::Sleep,
        Sfx::ToolStart,
        Sfx::ToolOk,
        Sfx::ToolFail,
        Sfx::Confirm,
        Sfx::Stop,
        Sfx::Whistle,
        Sfx::Alarm,
    ];

    #[test]
    fn every_sound_is_audible_bounded_short_and_click_free() {
        for s in ALL {
            let p = render(s);
            let secs = p.len() as f32 / RATE as f32;
            let peak = p.iter().fold(0.0f32, |a, x| a.max(x.abs()));
            assert!((0.1..3.0).contains(&secs), "{s:?} lasts {secs}s");
            assert!((0.1..=0.6).contains(&peak), "{s:?} peak {peak}");
            assert!(
                p[0].abs() < 0.05 && p[p.len() - 1].abs() < 0.02,
                "{s:?} clicks"
            );
        }
    }

    #[test]
    fn sounds_differ_and_chatter_levels_map() {
        assert_ne!(render(Sfx::ToolOk), render(Sfx::ToolFail));
        assert!(render(Sfx::Boot).len() > render(Sfx::ToolStart).len());
        assert_eq!(chatter_level_secs("off"), 0);
        assert!(chatter_level_secs("often") < chatter_level_secs("normal"));
    }
}
