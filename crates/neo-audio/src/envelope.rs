//! Attack/release envelope follower: fast rise, slow fall, so bars never flicker (§23.2).

#[derive(Debug, Clone, Copy)]
pub struct Envelope {
    attack: f32,
    release: f32,
    value: f32,
}

impl Envelope {
    /// `attack_ms`/`release_ms` are time constants; `frame_ms` is the update interval.
    pub fn new(attack_ms: f32, release_ms: f32, frame_ms: f32) -> Self {
        Self {
            attack: coeff(attack_ms, frame_ms),
            release: coeff(release_ms, frame_ms),
            value: 0.0,
        }
    }

    pub fn update(&mut self, target: f32) -> f32 {
        let c = if target > self.value {
            self.attack
        } else {
            self.release
        };
        self.value = if c >= 1.0 {
            target
        } else {
            self.value + (target - self.value) * c
        };
        self.value
    }

    pub fn value(&self) -> f32 {
        self.value
    }
}

/// One-pole smoothing coefficient: fraction of the gap closed per frame.
fn coeff(tau_ms: f32, frame_ms: f32) -> f32 {
    if tau_ms <= 0.0 {
        1.0
    } else {
        1.0 - (-frame_ms / tau_ms).exp()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rises_fast_falls_slow() {
        let mut e = Envelope::new(10.0, 150.0, 10.0);
        let up = e.update(1.0);
        assert!(up > 0.6, "attack too slow: {up}");
        for _ in 0..20 {
            e.update(1.0);
        }
        let down = e.update(0.0);
        assert!(down > 0.9, "release too fast: {down}");
    }

    #[test]
    fn zero_time_constant_is_instant() {
        let mut e = Envelope::new(0.0, 0.0, 10.0);
        assert_eq!(e.update(0.7), 0.7);
        assert_eq!(e.update(0.1), 0.1);
    }
}
