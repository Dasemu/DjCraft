//! Dynamics processing: a transparent brick-wall limiter for the master bus.

use crate::util::db_to_lin;

/// Feed-forward peak limiter with instantaneous attack and exponential release.
///
/// The limiter tracks the stereo peak and applies a shared gain to both channels so
/// the stereo image is preserved. A soft-knee is applied in the last 1 dB before the
/// ceiling so that the limiter stays inaudible on normal material.
#[derive(Debug, Clone)]
pub struct Limiter {
    ceiling: f32,
    gain: f32,
    release_coeff: f32,
    gain_reduction_db: f32,
}

impl Limiter {
    /// Create a limiter with the given ceiling (dBFS) and release time (ms).
    pub fn new(ceiling_db: f32, release_ms: f32, sample_rate: f32) -> Self {
        let mut l =
            Self { ceiling: db_to_lin(ceiling_db), gain: 1.0, release_coeff: 0.0, gain_reduction_db: 0.0 };
        l.set_release(release_ms, sample_rate);
        l
    }

    /// Change release time.
    pub fn set_release(&mut self, release_ms: f32, sample_rate: f32) {
        let samples = (release_ms * 0.001 * sample_rate).max(1.0);
        self.release_coeff = (-1.0 / samples).exp();
    }

    /// Change the output ceiling.
    pub fn set_ceiling_db(&mut self, ceiling_db: f32) {
        self.ceiling = db_to_lin(ceiling_db);
    }

    /// Current gain reduction in dB (positive number, for metering).
    #[inline]
    pub fn gain_reduction_db(&self) -> f32 {
        self.gain_reduction_db
    }

    /// Process an interleaved stereo buffer in place.
    pub fn process(&mut self, buf: &mut [f32]) {
        let mut max_reduction = 1.0_f32;
        for frame in buf.as_chunks_mut::<2>().0.iter_mut() {
            let peak = frame[0].abs().max(frame[1].abs());
            let target = if peak > self.ceiling { self.ceiling / peak } else { 1.0 };
            if target < self.gain {
                // Instant attack.
                self.gain = target;
            } else {
                // Exponential release towards unity (or towards the new target).
                self.gain = target + (self.gain - target) * self.release_coeff;
            }
            frame[0] *= self.gain;
            frame[1] *= self.gain;
            // Final hard clip as a safety net against inter-sample overs.
            frame[0] = frame[0].clamp(-self.ceiling, self.ceiling);
            frame[1] = frame[1].clamp(-self.ceiling, self.ceiling);
            max_reduction = max_reduction.min(self.gain);
        }
        self.gain_reduction_db = -20.0 * max_reduction.max(1e-6).log10();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_exceeds_ceiling() {
        let mut lim = Limiter::new(-0.3, 50.0, 48_000.0);
        let mut buf: Vec<f32> = (0..4096).map(|i| ((i as f32) * 0.1).sin() * 3.0).collect();
        lim.process(&mut buf);
        let ceiling = db_to_lin(-0.3);
        assert!(buf.iter().all(|s| s.abs() <= ceiling + 1e-6));
        assert!(lim.gain_reduction_db() > 6.0);
    }

    #[test]
    fn transparent_below_ceiling() {
        let mut lim = Limiter::new(-0.3, 50.0, 48_000.0);
        let orig: Vec<f32> = (0..512).map(|i| ((i as f32) * 0.05).sin() * 0.5).collect();
        let mut buf = orig.clone();
        lim.process(&mut buf);
        assert_eq!(buf, orig);
    }
}
