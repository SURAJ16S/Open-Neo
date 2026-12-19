//! Streaming linear resampler. Good enough for speech at 16 kHz (VAD/STT input) and for
//! playing TTS at the device rate. Swap for `rubato` (plan §4.1) if quality needs it;
//! the interface stays the same.

#[derive(Debug, Clone)]
pub struct Resampler {
    /// Input samples consumed per output sample.
    step: f64,
    /// Fractional read position relative to `prev`.
    pos: f64,
    prev: f32,
    primed: bool,
}

impl Resampler {
    pub fn new(from_hz: u32, to_hz: u32) -> Self {
        Self {
            step: from_hz as f64 / to_hz as f64,
            pos: 0.0,
            prev: 0.0,
            primed: false,
        }
    }

    pub fn is_passthrough(&self) -> bool {
        self.step == 1.0
    }

    /// Resample a chunk, appending to `out`. State carries across chunks, so feeding
    /// audio in arbitrary pieces gives the same result as one big call.
    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        if self.is_passthrough() {
            out.extend_from_slice(input);
            return;
        }
        for &cur in input {
            if !self.primed {
                self.prev = cur;
                self.primed = true;
                continue;
            }
            // Emit every output sample that falls between prev (t=0) and cur (t=1).
            while self.pos < 1.0 {
                let p = self.pos as f32;
                out.push(self.prev + (cur - self.prev) * p);
                self.pos += self.step;
            }
            self.pos -= 1.0;
            self.prev = cur;
        }
    }
}

/// Average interleaved channels down to mono.
pub fn downmix(interleaved: &[f32], channels: usize, out: &mut Vec<f32>) {
    if channels <= 1 {
        out.extend_from_slice(interleaved);
        return;
    }
    out.extend(
        interleaved
            .chunks_exact(channels)
            .map(|f| f.iter().sum::<f32>() / channels as f32),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sine;

    #[test]
    fn length_ratio() {
        let input = vec![0.0; 48_000];
        let mut out = Vec::new();
        Resampler::new(48_000, 16_000).process(&input, &mut out);
        assert!((out.len() as i64 - 16_000).abs() <= 2, "{}", out.len());
        let mut up = Vec::new();
        Resampler::new(16_000, 48_000).process(&vec![0.0; 16_000], &mut up);
        assert!((up.len() as i64 - 48_000).abs() <= 4, "{}", up.len());
    }

    #[test]
    fn chunking_does_not_change_output() {
        let s = sine(440.0, 44_100, 4410, 0.5);
        let mut whole = Vec::new();
        Resampler::new(44_100, 16_000).process(&s, &mut whole);
        let mut parts = Vec::new();
        let mut r = Resampler::new(44_100, 16_000);
        for c in s.chunks(97) {
            r.process(c, &mut parts);
        }
        assert_eq!(whole, parts);
    }

    #[test]
    fn preserves_frequency() {
        // 1 kHz at 48k → 16k should still read as 1 kHz in the analyzer.
        let s = sine(1000.0, 48_000, 48_000, 0.5);
        let mut out = Vec::new();
        Resampler::new(48_000, 16_000).process(&s, &mut out);
        let mut a = crate::Analyzer::new(crate::AnalyzerConfig::default());
        let f = a.process(&out[..512]);
        let loudest = f
            .bands
            .iter()
            .enumerate()
            .max_by_key(|(_, v)| **v)
            .unwrap()
            .0;
        assert!(loudest.abs_diff(a.band_for_hz(1000.0)) <= 1);
    }

    #[test]
    fn downmix_averages() {
        let mut out = Vec::new();
        downmix(&[1.0, 0.0, 0.5, 0.5], 2, &mut out);
        assert_eq!(out, vec![0.5, 0.5]);
    }
}
