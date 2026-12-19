//! Turns a stream of 20 ms mic frames into utterances: VAD + endpointing with pre-roll so
//! the first syllable isn't clipped, a hard length cap, and an echo gate that demands
//! louder speech while Neo's own voice is playing (a stand-in for real echo cancellation,
//! plan §5: the speakers leak into the mic at about -48 dB on the dev laptop).

use std::collections::VecDeque;

use neo_audio::{EndpointConfig, Endpointer, EnergyVad, Vad, VadEvent};

/// 20 ms at 16 kHz.
pub const FRAME: usize = 320;
const PREROLL: usize = 16_000 * 300 / 1000;
const MAX_UTTERANCE: usize = 16_000 * 20;

#[derive(Debug, Clone, PartialEq)]
pub enum CaptureEvent {
    /// The user started talking (drives barge-in and the Listening state).
    SpeechStart,
    /// A complete utterance, 16 kHz mono, including ~300 ms of pre-roll.
    Utterance(Vec<f32>),
    /// An utterance heard while Neo itself was speaking. Mostly Neo's own voice leaking into the
    /// mic, but it is how "stop" gets through while Neo talks, so the loop transcribes it and
    /// acts only on stop words.
    OverSpeech(Vec<f32>),
}

pub struct UtteranceCapture {
    vad: EnergyVad,
    ep: Endpointer,
    preroll: VecDeque<f32>,
    buf: Vec<f32>,
    recording: bool,
    normal_margin_db: f32,
    /// Extra dB of speech-over-noise required while the speaker is playing.
    pub echo_margin_db: f32,
}

/// A little more patient than the 300 ms default: people breathe between phrases, and the GPU
/// recognizer gives back more than the extra 150 ms costs.
fn end_of_turn() -> EndpointConfig {
    EndpointConfig {
        hangover_ms: 450,
        ..EndpointConfig::default()
    }
}

impl Default for UtteranceCapture {
    fn default() -> Self {
        let vad = EnergyVad::default();
        Self {
            normal_margin_db: vad.margin_db,
            vad,
            ep: Endpointer::new(end_of_turn()),
            preroll: VecDeque::with_capacity(PREROLL + FRAME),
            buf: Vec::new(),
            recording: false,
            echo_margin_db: 12.0,
        }
    }
}

impl UtteranceCapture {
    pub fn in_speech(&self) -> bool {
        self.recording
    }

    /// Feed one 20 ms frame. `speaker_active` = Neo's voice is playing right now.
    pub fn push(&mut self, frame: &[f32], speaker_active: bool) -> Option<CaptureEvent> {
        self.vad.margin_db = self.normal_margin_db
            + if speaker_active {
                self.echo_margin_db
            } else {
                0.0
            };
        let prob = self.vad.speech_prob(frame);
        let event = self.ep.push(prob);
        if self.recording {
            self.buf.extend_from_slice(frame);
        } else {
            self.preroll.extend(frame.iter().copied());
            while self.preroll.len() > PREROLL {
                self.preroll.pop_front();
            }
        }
        match event {
            Some(VadEvent::SpeechStart { .. }) => {
                self.recording = true;
                self.buf.clear();
                self.buf.extend(self.preroll.drain(..));
                Some(CaptureEvent::SpeechStart)
            }
            Some(VadEvent::SpeechEnd { .. }) => self.finish(),
            None if self.recording && self.buf.len() >= MAX_UTTERANCE => {
                // Talking for 20 s straight: cut here so the turn still happens.
                self.ep = Endpointer::new(end_of_turn());
                self.finish()
            }
            None => None,
        }
    }

    fn finish(&mut self) -> Option<CaptureEvent> {
        self.recording = false;
        Some(CaptureEvent::Utterance(std::mem::take(&mut self.buf)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use neo_audio::sine;

    fn noise(n: usize, amp: f32, seed: &mut u32) -> Vec<f32> {
        (0..n)
            .map(|_| {
                *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                amp * ((*seed >> 8) as f32 / (1 << 24) as f32 * 2.0 - 1.0)
            })
            .collect()
    }

    /// Feed (speech?, amplitude, ms) segments; returns events with the frame index.
    fn run(
        c: &mut UtteranceCapture,
        segs: &[(f32, u32)],
        speaker: bool,
    ) -> Vec<(usize, CaptureEvent)> {
        let mut seed = 9;
        let mut out = vec![];
        let mut i = 0;
        for &(amp, ms) in segs {
            for _ in 0..ms / 20 {
                let mut f = noise(FRAME, 0.003, &mut seed);
                if amp > 0.0 {
                    for (s, v) in f.iter_mut().zip(sine(220.0, 16_000, FRAME, amp)) {
                        *s += v;
                    }
                }
                if let Some(e) = c.push(&f, speaker) {
                    out.push((i, e));
                }
                i += 1;
            }
        }
        out
    }

    #[test]
    fn captures_utterance_with_preroll() {
        let mut c = UtteranceCapture::default();
        let ev = run(&mut c, &[(0.0, 1000), (0.3, 600), (0.0, 600)], false);
        assert_eq!(ev.len(), 2, "{ev:?}");
        assert_eq!(ev[0].1, CaptureEvent::SpeechStart);
        let CaptureEvent::Utterance(pcm) = &ev[1].1 else {
            panic!()
        };
        // 600 ms speech + 300 ms pre-roll + ~450 ms hangover, give or take a frame or two.
        let ms = pcm.len() / 16;
        assert!((1250..=1450).contains(&ms), "utterance {ms} ms");
        // Pre-roll starts before the voice: the first 100 ms are near-silent.
        let head = pcm[..1600].iter().map(|s| s.abs()).fold(0.0, f32::max);
        assert!(
            head < 0.05,
            "pre-roll should hold the quiet lead-in, peak {head}"
        );
    }

    #[test]
    fn echo_gate_ignores_quiet_playback_but_hears_loud_speech() {
        // Neo's voice leaking back at a modest level: not a barge-in.
        let mut c = UtteranceCapture::default();
        assert!(run(&mut c, &[(0.0, 1000), (0.02, 800), (0.0, 400)], true).is_empty());
        // The user talking over it, clearly louder: barge-in.
        let mut c = UtteranceCapture::default();
        let ev = run(&mut c, &[(0.0, 1000), (0.4, 600), (0.0, 400)], true);
        assert_eq!(ev.first().map(|e| &e.1), Some(&CaptureEvent::SpeechStart));
    }

    #[test]
    fn long_monologue_is_cut() {
        let mut c = UtteranceCapture::default();
        let ev = run(&mut c, &[(0.0, 600), (0.3, 21_000)], false);
        assert!(ev.iter().any(|e| matches!(e.1, CaptureEvent::Utterance(_))));
    }
}
