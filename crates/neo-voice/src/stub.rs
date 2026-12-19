//! Stand-in engines for tests and for machines with no speech engine.

use std::collections::VecDeque;

use crate::{Stt, Tts, VoiceError};

/// Returns pre-set transcripts in order, ignoring the audio.
#[derive(Default)]
pub struct ScriptedStt {
    pub lines: VecDeque<String>,
}

impl ScriptedStt {
    pub fn new<I: IntoIterator<Item = S>, S: Into<String>>(lines: I) -> Self {
        Self {
            lines: lines.into_iter().map(Into::into).collect(),
        }
    }
}

impl Stt for ScriptedStt {
    fn transcribe(&mut self, _pcm: &[f32]) -> Result<String, VoiceError> {
        Ok(self.lines.pop_front().unwrap_or_default())
    }
    fn name(&self) -> &str {
        "scripted"
    }
}

/// "Speaks" by producing a soft blip per word: real audio with the right length and rhythm,
/// so playback, Speaking state and barge-in can be exercised without a voice.
pub struct ToneTts {
    pub rate: u32,
    pub ms_per_word: u32,
}

impl Default for ToneTts {
    fn default() -> Self {
        Self {
            rate: 16_000,
            ms_per_word: 180,
        }
    }
}

impl Tts for ToneTts {
    fn synthesize(&mut self, text: &str) -> Result<(Vec<f32>, u32), VoiceError> {
        let words = text.split_whitespace().count().max(1);
        let per = (self.rate * self.ms_per_word / 1000) as usize;
        let mut out = Vec::with_capacity(words * per);
        for w in 0..words {
            let f = 300.0 + 40.0 * (w % 5) as f32;
            for i in 0..per {
                let t = i as f32 / self.rate as f32;
                let env = (i as f32 / per as f32 * std::f32::consts::PI).sin().powi(2);
                out.push(0.08 * env * (2.0 * std::f32::consts::PI * f * t).sin());
            }
        }
        Ok((out, self.rate))
    }
    fn name(&self) -> &str {
        "tone"
    }
}
