//! FFT band analyzer for one audio channel.
//!
//! Log-spaced bands across the speech range, per-band attack/release smoothing,
//! RMS, spectral centroid and a simple spectral-flux onset detector (§23.1-23.2).

use std::sync::Arc;

use realfft::{RealFftPlanner, RealToComplex, num_complex::Complex};

use crate::Envelope;

pub const BANDS: usize = 64;

#[derive(Debug, Clone, Copy)]
pub struct AnalyzerConfig {
    pub sample_rate: u32,
    /// FFT window size (power of two).
    pub fft_size: usize,
    pub min_hz: f32,
    pub max_hz: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
    /// How often `process` is called, for envelope time constants.
    pub frame_ms: f32,
    /// dB mapped to band value 0 and 255.
    pub floor_db: f32,
    pub ceil_db: f32,
}

impl Default for AnalyzerConfig {
    fn default() -> Self {
        Self {
            sample_rate: 16_000,
            fft_size: 512,
            min_hz: 80.0,
            max_hz: 7_500.0,
            attack_ms: 10.0,
            release_ms: 160.0,
            frame_ms: 16.0,
            floor_db: -70.0,
            ceil_db: -10.0,
        }
    }
}

/// Analysis result for one channel.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChannelFrame {
    pub rms: f32,
    /// 0..1 across `min_hz..max_hz`.
    pub centroid: f32,
    /// 0..1.
    pub onset: f32,
    pub bands: [u8; BANDS],
}

impl Default for ChannelFrame {
    fn default() -> Self {
        Self {
            rms: 0.0,
            centroid: 0.0,
            onset: 0.0,
            bands: [0; BANDS],
        }
    }
}

pub struct Analyzer {
    cfg: AnalyzerConfig,
    fft: Arc<dyn RealToComplex<f32>>,
    window: Vec<f32>,
    input: Vec<f32>,
    spectrum: Vec<Complex<f32>>,
    scratch: Vec<Complex<f32>>,
    /// FFT bin edges for each band: band i covers bins edges[i]..edges[i+1].
    edges: Vec<usize>,
    envs: Vec<Envelope>,
    prev_mag: Vec<f32>,
    onset_env: Envelope,
}

impl Analyzer {
    pub fn new(cfg: AnalyzerConfig) -> Self {
        assert!(
            cfg.fft_size.is_power_of_two(),
            "fft_size must be a power of two"
        );
        let fft = RealFftPlanner::<f32>::new().plan_fft_forward(cfg.fft_size);
        let window = (0..cfg.fft_size)
            .map(|i| {
                0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / cfg.fft_size as f32).cos()
            })
            .collect();
        let bins = cfg.fft_size / 2 + 1;
        let hz_per_bin = cfg.sample_rate as f32 / cfg.fft_size as f32;
        let mut edges: Vec<usize> = (0..=BANDS)
            .map(|i| {
                let hz = cfg.min_hz * (cfg.max_hz / cfg.min_hz).powf(i as f32 / BANDS as f32);
                ((hz / hz_per_bin).round() as usize).min(bins - 1)
            })
            .collect();
        // Low bands can collapse onto the same bin; force each band to own at least one bin.
        for i in 1..edges.len() {
            if edges[i] <= edges[i - 1] {
                edges[i] = edges[i - 1] + 1;
            }
        }
        Self {
            input: vec![0.0; cfg.fft_size],
            spectrum: fft.make_output_vec(),
            scratch: fft.make_scratch_vec(),
            fft,
            window,
            edges,
            envs: vec![Envelope::new(cfg.attack_ms, cfg.release_ms, cfg.frame_ms); BANDS],
            prev_mag: vec![0.0; bins],
            onset_env: Envelope::new(0.0, 120.0, cfg.frame_ms),
            cfg,
        }
    }

    pub fn config(&self) -> &AnalyzerConfig {
        &self.cfg
    }

    /// Analyze the most recent `fft_size` samples (shorter input is zero-padded at the front).
    pub fn process(&mut self, samples: &[f32]) -> ChannelFrame {
        let n = self.cfg.fft_size;
        let take = samples.len().min(n);
        let src = &samples[samples.len() - take..];
        let pad = n - take;
        let rms = if take == 0 {
            0.0
        } else {
            (src.iter().map(|s| s * s).sum::<f32>() / take as f32).sqrt()
        };

        self.input[..pad].fill(0.0);
        for (i, s) in src.iter().enumerate() {
            self.input[pad + i] = s * self.window[pad + i];
        }
        self.fft
            .process_with_scratch(&mut self.input, &mut self.spectrum, &mut self.scratch)
            .expect("buffer sizes come from the planner");

        // Normalise so a full-scale sine reads ~0 dB.
        let norm = 4.0 / n as f32;
        let mut flux = 0.0;
        let mut weighted = 0.0;
        let mut total = 0.0;
        for (k, c) in self.spectrum.iter().enumerate() {
            let m = c.norm() * norm;
            flux += (m - self.prev_mag[k]).max(0.0);
            self.prev_mag[k] = m;
            weighted += m * k as f32;
            total += m;
        }

        let mut bands = [0u8; BANDS];
        for (b, out) in bands.iter_mut().enumerate() {
            let (lo, hi) = (self.edges[b], self.edges[b + 1].max(self.edges[b] + 1));
            let hi = hi.min(self.spectrum.len());
            let peak = self.spectrum[lo.min(hi - 1)..hi]
                .iter()
                .map(|c| c.norm() * norm)
                .fold(0.0f32, f32::max);
            let db = 20.0 * peak.max(1e-9).log10();
            let level =
                ((db - self.cfg.floor_db) / (self.cfg.ceil_db - self.cfg.floor_db)).clamp(0.0, 1.0);
            *out = (self.envs[b].update(level) * 255.0).round() as u8;
        }

        let hz_per_bin = self.cfg.sample_rate as f32 / n as f32;
        let centroid_hz = if total > 1e-9 {
            weighted / total * hz_per_bin
        } else {
            0.0
        };
        let centroid =
            ((centroid_hz - self.cfg.min_hz) / (self.cfg.max_hz - self.cfg.min_hz)).clamp(0.0, 1.0);
        let onset = self.onset_env.update((flux * 2.0).clamp(0.0, 1.0));

        ChannelFrame {
            rms,
            centroid,
            onset,
            bands,
        }
    }

    /// Band index whose range contains `hz`.
    pub fn band_for_hz(&self, hz: f32) -> usize {
        let bin = (hz * self.cfg.fft_size as f32 / self.cfg.sample_rate as f32).round() as usize;
        self.edges
            .windows(2)
            .position(|w| bin >= w[0] && bin < w[1])
            .unwrap_or(BANDS - 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sine;

    fn loudest(bands: &[u8; BANDS]) -> usize {
        bands.iter().enumerate().max_by_key(|(_, v)| **v).unwrap().0
    }

    #[test]
    fn silence_is_dark() {
        let mut a = Analyzer::new(AnalyzerConfig::default());
        let f = a.process(&[0.0; 512]);
        assert_eq!(f.rms, 0.0);
        assert!(f.bands.iter().all(|&b| b == 0));
    }

    #[test]
    fn sine_lights_its_band() {
        let cfg = AnalyzerConfig::default();
        for hz in [200.0, 1000.0, 3000.0] {
            let mut a = Analyzer::new(cfg);
            let s = sine(hz, cfg.sample_rate, cfg.fft_size, 0.5);
            let f = a.process(&s);
            let got = loudest(&f.bands);
            let want = a.band_for_hz(hz);
            assert!(
                got.abs_diff(want) <= 1,
                "{hz} Hz: loudest band {got}, expected ~{want}"
            );
            assert!((f.rms - 0.5 / 2f32.sqrt()).abs() < 0.02, "rms {}", f.rms);
        }
    }

    #[test]
    fn centroid_tracks_brightness() {
        let cfg = AnalyzerConfig::default();
        let low = Analyzer::new(cfg)
            .process(&sine(300.0, 16_000, 512, 0.5))
            .centroid;
        let high = Analyzer::new(cfg)
            .process(&sine(4000.0, 16_000, 512, 0.5))
            .centroid;
        assert!(high > low + 0.3, "low {low} high {high}");
    }

    #[test]
    fn onset_spikes_when_sound_starts() {
        let mut a = Analyzer::new(AnalyzerConfig::default());
        let quiet = a.process(&[0.0; 512]).onset;
        let hit = a.process(&sine(800.0, 16_000, 512, 0.8)).onset;
        let steady = a.process(&sine(800.0, 16_000, 512, 0.8)).onset;
        assert!(hit > 0.5 && quiet == 0.0, "quiet {quiet} hit {hit}");
        assert!(steady < hit);
    }

    #[test]
    fn short_input_is_padded() {
        let mut a = Analyzer::new(AnalyzerConfig::default());
        let f = a.process(&sine(1000.0, 16_000, 100, 0.5));
        assert!(f.rms > 0.3);
    }

    #[test]
    fn every_band_owns_a_bin() {
        let a = Analyzer::new(AnalyzerConfig::default());
        assert!(a.edges.windows(2).all(|w| w[1] > w[0]));
    }
}
