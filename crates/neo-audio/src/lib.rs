//! neo-audio: turns raw PCM into the [`AudioMeter`] frames that drive the orb (master plan §23).
//!
//! Also owns device I/O (cpal/WASAPI), resampling and voice activity detection.

pub mod analyzer;
pub mod device;
pub mod envelope;
pub mod live;
pub mod os;
pub mod resample;
pub mod vad;

pub use analyzer::{Analyzer, AnalyzerConfig, ChannelFrame};
pub use device::{AudioError, Mic, Player, list_devices};
pub use envelope::Envelope;
pub use resample::{Resampler, downmix};
pub use vad::{EndpointConfig, Endpointer, EnergyVad, Vad, VadEvent};

use neo_core::{AudioMeter, NeoState};

/// Combine an output-channel (Neo's voice) and input-channel (mic) frame into one meter.
pub fn meter(t_ms: u32, state: NeoState, out: &ChannelFrame, inp: &ChannelFrame) -> AudioMeter {
    AudioMeter {
        t_ms,
        state,
        rms_out: out.rms,
        rms_in: inp.rms,
        centroid_out: out.centroid,
        onset: out.onset,
        bands_out: out.bands,
        bands_in: inp.bands,
    }
}

/// Generate a sine wave, handy for tests and the "play a sine wave" Phase 0 check.
pub fn sine(freq_hz: f32, sample_rate: u32, n: usize, amp: f32) -> Vec<f32> {
    (0..n)
        .map(|i| amp * (2.0 * std::f32::consts::PI * freq_hz * i as f32 / sample_rate as f32).sin())
        .collect()
}
