//! Live meter engine: mic → VAD + analyzer, Neo's voice → speakers + analyzer, one
//! [`AudioMeter`] frame every 16 ms (62.5 Hz, master plan §23.1).
//!
//! Shared by `neo --orb` (SSE transport) and the desktop app (Tauri channel). Runs on its own
//! thread because cpal streams must stay on the thread that opened them.

use std::sync::mpsc;
use std::time::{Duration, Instant};

use neo_core::{AudioMeter, NeoState};

use crate::{
    Analyzer, AnalyzerConfig, AudioError, EndpointConfig, Endpointer, EnergyVad, Mic, Player, Vad,
    meter,
};

const RATE: u32 = 16_000;
/// 256 samples at 16 kHz = 16 ms → 62.5 meter frames per second.
const HOP: usize = 256;

pub type MeterBytes = [u8; AudioMeter::WIRE_SIZE];

enum Cmd {
    Say,
    Think,
    Stop,
}

/// Handle to the running engine. Dropping it stops the engine and closes the devices.
pub struct LiveMeter {
    tx: mpsc::Sender<Cmd>,
    pub mic_name: String,
    pub speaker_name: Option<String>,
}

impl LiveMeter {
    /// Open the default mic (required) and speakers (optional) and start publishing frames.
    /// `publish` runs on the engine thread for every frame; keep it cheap.
    pub fn start(publish: impl FnMut(&MeterBytes) + Send + 'static) -> Result<Self, AudioError> {
        let (tx, rx) = mpsc::channel();
        let (ready_tx, ready_rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("neo-live-meter".into())
            .spawn(move || {
                let mic = match Mic::open_default(RATE) {
                    Ok(m) => m,
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                        return;
                    }
                };
                let player = Player::open_default().ok(); // the orb still works without speakers
                let _ = ready_tx.send(Ok((
                    mic.device_name.clone(),
                    player.as_ref().map(|p| p.device_name.clone()),
                )));
                run(mic, player, &rx, publish);
            })
            .map_err(|e| AudioError::Device(e.to_string()))?;
        let (mic_name, speaker_name) = ready_rx
            .recv()
            .map_err(|_| AudioError::Device("audio thread exited".into()))??;
        Ok(Self {
            tx,
            mic_name,
            speaker_name,
        })
    }

    /// Play the synthetic test voice (exercises the speaking state with real output audio).
    pub fn say(&self) {
        let _ = self.tx.send(Cmd::Say);
    }

    /// Show the thinking state for a moment.
    pub fn think(&self) {
        let _ = self.tx.send(Cmd::Think);
    }
}

impl Drop for LiveMeter {
    fn drop(&mut self) {
        let _ = self.tx.send(Cmd::Stop);
    }
}

fn run(
    mut mic: Mic,
    mut player: Option<Player>,
    rx: &mpsc::Receiver<Cmd>,
    mut publish: impl FnMut(&MeterBytes),
) {
    let cfg = AnalyzerConfig {
        frame_ms: 16.0,
        ..AnalyzerConfig::default()
    };
    let (mut an_in, mut an_out) = (Analyzer::new(cfg), Analyzer::new(cfg));
    let mut vad = EnergyVad::default();
    let mut ep = Endpointer::new(EndpointConfig {
        frame_ms: 16,
        ..EndpointConfig::default()
    });

    let start = Instant::now();
    let mut pending: Vec<f32> = Vec::new();
    let mut win_in = vec![0.0f32; 512];
    // Neo's voice: the 16 kHz copy of what's playing, read in step with the clock.
    let mut voice: Vec<f32> = Vec::new();
    let mut voice_start = Instant::now();
    let mut think_until = Instant::now();

    loop {
        loop {
            match rx.try_recv() {
                Ok(Cmd::Say) => {
                    voice = synth_voice(RATE, 2.6);
                    voice_start = Instant::now();
                    if let Some(p) = player.as_mut() {
                        p.flush();
                        p.push(&voice, RATE);
                    }
                }
                Ok(Cmd::Think) => think_until = Instant::now() + Duration::from_millis(2500),
                Ok(Cmd::Stop) | Err(mpsc::TryRecvError::Disconnected) => return,
                Err(mpsc::TryRecvError::Empty) => break,
            }
        }

        std::thread::sleep(Duration::from_millis(4));
        mic.read(&mut pending);
        let mut used = 0;
        while pending.len() - used >= HOP {
            let hop = &pending[used..used + HOP];
            used += HOP;
            win_in.drain(..HOP);
            win_in.extend_from_slice(hop);
            ep.push(vad.speech_prob(hop));
            let fin = an_in.process(&win_in);

            let pos = (voice_start.elapsed().as_secs_f64() * RATE as f64) as usize;
            let speaking = pos < voice.len();
            let fout = if speaking {
                an_out.process(&voice[..pos.max(1)])
            } else {
                an_out.process(&[])
            };
            let state = if speaking {
                NeoState::Speaking
            } else if Instant::now() < think_until {
                NeoState::Thinking
            } else if ep.in_speech() {
                NeoState::Listening
            } else {
                NeoState::Idle
            };
            let m = meter(start.elapsed().as_millis() as u32, state, &fout, &fin);
            publish(&m.to_bytes());
        }
        pending.drain(..used);
    }
}

/// Turns paired mic / speaker audio (16 kHz, in step) into orb meter frames, one per 16 ms hop.
/// Used by the voice loop's audio thread so the desktop orb shows Neo's real voice and the
/// user's mic from a single pair of device streams.
pub struct MeterTap {
    an_in: Analyzer,
    an_out: Analyzer,
    win_in: Vec<f32>,
    win_out: Vec<f32>,
    mic: Vec<f32>,
    out: Vec<f32>,
    start: Instant,
}

impl Default for MeterTap {
    fn default() -> Self {
        let cfg = AnalyzerConfig {
            frame_ms: 16.0,
            ..AnalyzerConfig::default()
        };
        Self {
            an_in: Analyzer::new(cfg),
            an_out: Analyzer::new(cfg),
            win_in: vec![0.0; 512],
            win_out: vec![0.0; 512],
            mic: Vec::new(),
            out: Vec::new(),
            start: Instant::now(),
        }
    }
}

impl MeterTap {
    /// Feed equal-length mic and speaker chunks; `publish` gets a frame per completed hop.
    pub fn push(
        &mut self,
        mic: &[f32],
        out: &[f32],
        state: NeoState,
        mut publish: impl FnMut(&MeterBytes),
    ) {
        self.mic.extend_from_slice(mic);
        self.out.extend_from_slice(out);
        while self.mic.len() >= HOP && self.out.len() >= HOP {
            self.win_in.drain(..HOP);
            self.win_in.extend(self.mic.drain(..HOP));
            self.win_out.drain(..HOP);
            self.win_out.extend(self.out.drain(..HOP));
            let fin = self.an_in.process(&self.win_in);
            let fout = self.an_out.process(&self.win_out);
            let m = meter(self.start.elapsed().as_millis() as u32, state, &fout, &fin);
            publish(&m.to_bytes());
        }
    }
}

/// A speech-like test signal: a gliding voiced tone with formant-weighted harmonics and a
/// syllable envelope. Not speech, but it has speech's spectrum and rhythm, which is what the
/// visualizer reacts to.
pub fn synth_voice(rate: u32, secs: f32) -> Vec<f32> {
    let n = (rate as f32 * secs) as usize;
    let mut out = Vec::with_capacity(n);
    let mut phase = 0.0f32;
    for i in 0..n {
        let t = i as f32 / rate as f32;
        let f0 = 130.0 + 25.0 * (t * 1.3).sin() + 6.0 * (t * 5.5).sin();
        phase += f0 / rate as f32;
        let mut s = 0.0;
        for h in 1..=24 {
            let f = f0 * h as f32;
            let formants = (-(f - 600.0).powi(2) / 60_000.0).exp()
                + 0.6 * (-(f - 1_400.0).powi(2) / 120_000.0).exp()
                + 0.3 * (-(f - 2_600.0).powi(2) / 200_000.0).exp();
            s += formants * (2.0 * std::f32::consts::PI * phase * h as f32).sin();
        }
        let syllable = ((t * 4.3 * std::f32::consts::PI).sin().abs()).powf(0.6);
        let fade = (t / 0.05).min(1.0) * ((secs - t) / 0.1).clamp(0.0, 1.0);
        out.push(0.1 * s * syllable * fade);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tap_emits_one_frame_per_hop_with_both_channels() {
        let mut tap = MeterTap::default();
        let voice = synth_voice(RATE, 0.5);
        let quiet = vec![0.0f32; voice.len()];
        let mut frames = Vec::new();
        for (m, o) in quiet.chunks(320).zip(voice.chunks(320)) {
            tap.push(m, o, NeoState::Speaking, |b| frames.push(*b));
        }
        assert_eq!(frames.len(), voice.len() / HOP);
        let f32_at = |b: &MeterBytes, i: usize| f32::from_le_bytes(b[i..i + 4].try_into().unwrap());
        assert!(frames.iter().all(|b| b[4] == NeoState::Speaking as u8));
        let loudest_out = frames.iter().map(|b| f32_at(b, 5)).fold(0.0, f32::max);
        let loudest_in = frames.iter().map(|b| f32_at(b, 9)).fold(0.0, f32::max);
        assert!(
            loudest_out > 0.02 && loudest_in == 0.0,
            "out {loudest_out} in {loudest_in}"
        );
    }

    #[test]
    fn synthetic_voice_is_speech_band_and_bounded() {
        let v = synth_voice(RATE, 1.0);
        assert_eq!(v.len(), RATE as usize);
        assert!(v.iter().all(|s| s.abs() <= 1.0));
        let mut a = Analyzer::new(AnalyzerConfig::default());
        let f = a.process(&v[4000..4512]);
        assert!(f.rms > 0.01);
        // Energy sits in the speech range, not at the extremes.
        assert!(
            f.centroid > 0.02 && f.centroid < 0.6,
            "centroid {}",
            f.centroid
        );
    }
}
