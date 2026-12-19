//! Voice activity detection + endpointing (master plan §5.1-5.3, pitfall 4).
//!
//! [`Vad`] is the swappable model interface (Silero via ONNX later). [`EnergyVad`] is a
//! dependency-free fallback that tracks the room's noise floor. [`Endpointer`] turns
//! per-frame probabilities into SpeechStart / SpeechEnd with a tunable end-of-turn patience.

pub trait Vad: Send {
    /// Probability (0..1) that `frame` contains speech. Frames are 16 kHz mono.
    fn speech_prob(&mut self, frame: &[f32]) -> f32;
}

/// Adaptive energy detector: speech is a frame well above the tracked noise floor.
#[derive(Debug, Clone)]
pub struct EnergyVad {
    noise_db: f32,
    /// dB above the noise floor that counts as clearly speech.
    pub margin_db: f32,
    /// Absolute floor: nothing quieter than this is speech, however quiet the room.
    pub min_db: f32,
    /// Frames still used purely to measure the room (no speech reported).
    warmup_left: u32,
}

/// 500 ms at 20 ms frames. Windows mic arrays fade in for ~300 ms after the stream opens
/// (measured: -76 dB → -44 dB), so calibration must outlast that. The mic opens once at
/// startup, not per turn, so this costs nothing in normal use.
const WARMUP_FRAMES: u32 = 25;

impl Default for EnergyVad {
    fn default() -> Self {
        Self {
            noise_db: -60.0,
            margin_db: 12.0,
            min_db: -50.0,
            warmup_left: WARMUP_FRAMES,
        }
    }
}

pub fn rms_db(frame: &[f32]) -> f32 {
    if frame.is_empty() {
        return -120.0;
    }
    let rms = (frame.iter().map(|s| s * s).sum::<f32>() / frame.len() as f32).sqrt();
    20.0 * rms.max(1e-6).log10()
}

impl Vad for EnergyVad {
    fn speech_prob(&mut self, frame: &[f32]) -> f32 {
        let db = rms_db(frame);
        if self.warmup_left > 0 {
            // Calibrate on the room instead of assuming a silent one: otherwise a normal
            // room reads as speech for the first second (seen on real hardware).
            self.noise_db = if self.warmup_left == WARMUP_FRAMES {
                db
            } else {
                // Follow the level both ways (smoothed) so the fade-in doesn't pin the floor low.
                self.noise_db + (db - self.noise_db) * 0.5
            };
            self.warmup_left -= 1;
            return 0.0;
        }
        // Noise floor follows quiet frames quickly and loud frames very slowly,
        // so steady fans/hum get absorbed but speech doesn't.
        let rate = if db < self.noise_db { 0.2 } else { 0.01 };
        self.noise_db += (db - self.noise_db) * rate;
        if db < self.min_db {
            return 0.0;
        }
        let over = db - self.noise_db - self.margin_db;
        1.0 / (1.0 + (-over / 2.0).exp())
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum VadEvent {
    /// Speech began `ms` into the stream (backdated to the first voiced frame).
    SpeechStart { ms: u64 },
    /// Speech ended; `ms` is when the trailing silence began.
    SpeechEnd { ms: u64 },
}

#[derive(Debug, Clone, Copy)]
pub struct EndpointConfig {
    pub frame_ms: u32,
    pub threshold: f32,
    /// Voiced time needed before declaring speech (rejects clicks).
    pub min_speech_ms: u32,
    /// Silence needed before declaring end of turn. Plan target 250-300 ms; raise for
    /// users who pause to think (§30 "adjustable end-of-turn patience").
    pub hangover_ms: u32,
}

impl Default for EndpointConfig {
    fn default() -> Self {
        Self {
            frame_ms: 20,
            threshold: 0.5,
            min_speech_ms: 100,
            hangover_ms: 300,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Endpointer {
    cfg: EndpointConfig,
    t_ms: u64,
    in_speech: bool,
    voiced_ms: u32,
    voiced_start: u64,
    silent_ms: u32,
    silence_start: u64,
}

impl Endpointer {
    pub fn new(cfg: EndpointConfig) -> Self {
        Self {
            cfg,
            t_ms: 0,
            in_speech: false,
            voiced_ms: 0,
            voiced_start: 0,
            silent_ms: 0,
            silence_start: 0,
        }
    }

    pub fn in_speech(&self) -> bool {
        self.in_speech
    }

    /// Feed one frame's speech probability.
    pub fn push(&mut self, prob: f32) -> Option<VadEvent> {
        let now = self.t_ms;
        self.t_ms += self.cfg.frame_ms as u64;
        let voiced = prob >= self.cfg.threshold;
        if !self.in_speech {
            if voiced {
                if self.voiced_ms == 0 {
                    self.voiced_start = now;
                }
                self.voiced_ms += self.cfg.frame_ms;
                if self.voiced_ms >= self.cfg.min_speech_ms {
                    self.in_speech = true;
                    self.silent_ms = 0;
                    return Some(VadEvent::SpeechStart {
                        ms: self.voiced_start,
                    });
                }
            } else {
                self.voiced_ms = 0;
            }
            return None;
        }
        if voiced {
            self.silent_ms = 0;
            return None;
        }
        if self.silent_ms == 0 {
            self.silence_start = now;
        }
        self.silent_ms += self.cfg.frame_ms;
        if self.silent_ms >= self.cfg.hangover_ms {
            self.in_speech = false;
            self.voiced_ms = 0;
            return Some(VadEvent::SpeechEnd {
                ms: self.silence_start,
            });
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sine;

    /// Deterministic pseudo-noise.
    fn noise(n: usize, amp: f32, seed: &mut u32) -> Vec<f32> {
        (0..n)
            .map(|_| {
                *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                amp * ((*seed >> 8) as f32 / (1 << 24) as f32 * 2.0 - 1.0)
            })
            .collect()
    }

    fn run(segments: &[(bool, u32)]) -> Vec<VadEvent> {
        let mut vad = EnergyVad::default();
        let mut ep = Endpointer::new(EndpointConfig::default());
        let mut seed = 7;
        let mut events = vec![];
        for &(speech, ms) in segments {
            for _ in 0..ms / 20 {
                let mut f = noise(320, 0.003, &mut seed);
                if speech {
                    for (s, v) in f.iter_mut().zip(sine(220.0, 16_000, 320, 0.3)) {
                        *s += v;
                    }
                }
                if let Some(e) = ep.push(vad.speech_prob(&f)) {
                    events.push(e);
                }
            }
        }
        events
    }

    #[test]
    fn detects_one_utterance() {
        let ev = run(&[(false, 1000), (true, 800), (false, 600)]);
        assert_eq!(
            ev,
            vec![
                VadEvent::SpeechStart { ms: 1000 },
                VadEvent::SpeechEnd { ms: 1800 }
            ]
        );
    }

    #[test]
    fn short_pause_does_not_end_turn() {
        let ev = run(&[
            (false, 500),
            (true, 400),
            (false, 200),
            (true, 400),
            (false, 500),
        ]);
        assert_eq!(ev.len(), 2, "{ev:?}");
    }

    #[test]
    fn clicks_are_not_speech() {
        assert!(run(&[(false, 500), (true, 40), (false, 500)]).is_empty());
    }

    #[test]
    fn steady_noise_is_absorbed() {
        let mut vad = EnergyVad::default();
        let mut seed = 1;
        let mut last = 1.0;
        for _ in 0..400 {
            last = vad.speech_prob(&noise(320, 0.05, &mut seed));
        }
        assert!(last < 0.2, "fan noise still reads as speech: {last}");
    }

    #[test]
    fn room_noise_at_startup_is_not_speech() {
        let mut vad = EnergyVad::default();
        let mut ep = Endpointer::new(EndpointConfig::default());
        let mut seed = 3;
        for i in 0..100 {
            // ~-44 dB room after the ~300 ms fade-in measured on the dev laptop's mic array.
            let amp = 0.012 * (i as f32 / 15.0).min(1.0) + 0.0002;
            let f = noise(320, amp, &mut seed);
            assert_eq!(ep.push(vad.speech_prob(&f)), None);
        }
    }

    #[test]
    fn silence_is_minus_inf_ish() {
        assert!(rms_db(&[0.0; 320]) <= -119.0);
        assert!((rms_db(&sine(440.0, 16_000, 1600, 1.0)) + 3.0).abs() < 0.2);
    }
}
