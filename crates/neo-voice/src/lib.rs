//! neo-voice: the spoken conversation loop (master plan §5, §6).
//!
//! ```text
//! mic ─► UtteranceCapture (VAD + endpointing) ─► Stt ─► Agent ─► Clause events ─► Tts ─► speaker
//!                 │ SpeechStart while Neo talks = barge-in: flush speaker, cancel turn ▲
//! ```
//!
//! Speech engines sit behind [`Stt`] and [`Tts`] so the planned models (Parakeet, Kokoro)
//! drop in later. Today's backends: scripted/tone stubs for tests, and the offline Windows
//! speech engines (`sapi`) so the loop runs on this machine with no downloads.

pub mod capture;
pub mod echo;
#[cfg(windows)]
pub mod kokoro;
pub mod live;
pub mod noise;
pub mod patience;
#[cfg(windows)]
pub mod sapi;
pub mod sfx;
pub mod stub;
pub mod voice_loop;
pub mod wake;
#[cfg(feature = "whisper")]
pub mod whisper;

pub use capture::{CaptureEvent, UtteranceCapture};
pub use voice_loop::{AudioOut, VoiceLoop};

/// The Whisper model Neo recommends (file name), for setup hints.
pub fn whisper_model_hint() -> &'static str {
    "ggml-large-v3-turbo-q5_0.bin"
}

/// Sample rate used everywhere inside the loop (STT input, VAD).
pub const RATE: u32 = 16_000;

#[derive(Debug, thiserror::Error)]
pub enum VoiceError {
    #[error("speech engine unavailable: {0}")]
    Unavailable(String),
    #[error("speech engine failed: {0}")]
    Engine(String),
}

/// Speech-to-text. Called off the async runtime (it may block for a few hundred ms).
pub trait Stt: Send {
    /// Transcribe one utterance of 16 kHz mono audio. Empty string = nothing intelligible.
    fn transcribe(&mut self, pcm: &[f32]) -> Result<String, VoiceError>;
    fn name(&self) -> &str;
}

/// Text-to-speech. Called off the async runtime, one clause at a time.
pub trait Tts: Send {
    /// Returns mono samples and their sample rate.
    fn synthesize(&mut self, text: &str) -> Result<(Vec<f32>, u32), VoiceError>;
    fn name(&self) -> &str;
}
