//! Transposed direct-form II biquad filter (RBJ cookbook coefficients).

use std::f32::consts::PI;

/// Filter response types supported by [`BiquadCoeffs::compute`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FilterType {
    /// Second order low-pass.
    LowPass,
    /// Second order high-pass.
    HighPass,
    /// Constant 0 dB peak band-pass.
    BandPass,
    /// Notch (band-reject).
    Notch,
    /// Peaking EQ with gain in dB.
    Peaking { gain_db: f32 },
    /// Low shelf with gain in dB.
    LowShelf { gain_db: f32 },
    /// High shelf with gain in dB.
    HighShelf { gain_db: f32 },
    /// Second order all-pass (used by the phaser).
    AllPass,
}

/// Normalised biquad coefficients (`a0` folded in).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BiquadCoeffs {
    /// Feed-forward coefficients.
    pub b0: f32,
    /// Feed-forward coefficients.
    pub b1: f32,
    /// Feed-forward coefficients.
    pub b2: f32,
    /// Feedback coefficients (sign convention: `y = ... - a1*y1 - a2*y2`).
    pub a1: f32,
    /// Feedback coefficients.
    pub a2: f32,
}

impl Default for BiquadCoeffs {
    fn default() -> Self {
        Self::identity()
    }
}

impl BiquadCoeffs {
    /// Pass-through coefficients.
    pub const fn identity() -> Self {
        Self { b0: 1.0, b1: 0.0, b2: 0.0, a1: 0.0, a2: 0.0 }
    }

    /// Compute coefficients from the Audio EQ Cookbook (Robert Bristow-Johnson).
    ///
    /// `freq` is clamped to a stable range below Nyquist.
    pub fn compute(kind: FilterType, sample_rate: f32, freq: f32, q: f32) -> Self {
        let freq = freq.clamp(10.0, sample_rate * 0.49);
        let q = q.max(0.05);
        let w0 = 2.0 * PI * freq / sample_rate;
        let (sin_w0, cos_w0) = w0.sin_cos();
        let alpha = sin_w0 / (2.0 * q);

        let (b0, b1, b2, a0, a1, a2) = match kind {
            FilterType::LowPass => {
                let b1 = 1.0 - cos_w0;
                (b1 / 2.0, b1, b1 / 2.0, 1.0 + alpha, -2.0 * cos_w0, 1.0 - alpha)
            }
            FilterType::HighPass => {
                let b1 = -(1.0 + cos_w0);
                ((1.0 + cos_w0) / 2.0, b1, (1.0 + cos_w0) / 2.0, 1.0 + alpha, -2.0 * cos_w0, 1.0 - alpha)
            }
            FilterType::BandPass => (alpha, 0.0, -alpha, 1.0 + alpha, -2.0 * cos_w0, 1.0 - alpha),
            FilterType::Notch => (1.0, -2.0 * cos_w0, 1.0, 1.0 + alpha, -2.0 * cos_w0, 1.0 - alpha),
            FilterType::AllPass => {
                (1.0 - alpha, -2.0 * cos_w0, 1.0 + alpha, 1.0 + alpha, -2.0 * cos_w0, 1.0 - alpha)
            }
            FilterType::Peaking { gain_db } => {
                let a = 10.0_f32.powf(gain_db / 40.0);
                (
                    1.0 + alpha * a,
                    -2.0 * cos_w0,
                    1.0 - alpha * a,
                    1.0 + alpha / a,
                    -2.0 * cos_w0,
                    1.0 - alpha / a,
                )
            }
            FilterType::LowShelf { gain_db } => {
                let a = 10.0_f32.powf(gain_db / 40.0);
                let sqrt_a = a.sqrt();
                let two_sqrt_a_alpha = 2.0 * sqrt_a * alpha;
                (
                    a * ((a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha),
                    2.0 * a * ((a - 1.0) - (a + 1.0) * cos_w0),
                    a * ((a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha),
                    (a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha,
                    -2.0 * ((a - 1.0) + (a + 1.0) * cos_w0),
                    (a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha,
                )
            }
            FilterType::HighShelf { gain_db } => {
                let a = 10.0_f32.powf(gain_db / 40.0);
                let sqrt_a = a.sqrt();
                let two_sqrt_a_alpha = 2.0 * sqrt_a * alpha;
                (
                    a * ((a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha),
                    -2.0 * a * ((a - 1.0) + (a + 1.0) * cos_w0),
                    a * ((a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha),
                    (a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha,
                    2.0 * ((a - 1.0) - (a + 1.0) * cos_w0),
                    (a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha,
                )
            }
        };

        let inv_a0 = 1.0 / a0;
        Self { b0: b0 * inv_a0, b1: b1 * inv_a0, b2: b2 * inv_a0, a1: a1 * inv_a0, a2: a2 * inv_a0 }
    }
}

/// Stereo biquad filter (independent state per channel, shared coefficients).
#[derive(Debug, Clone, Copy)]
pub struct Biquad {
    coeffs: BiquadCoeffs,
    // Transposed direct form II state per channel.
    z1: [f32; 2],
    z2: [f32; 2],
}

impl Default for Biquad {
    fn default() -> Self {
        Self::new(BiquadCoeffs::identity())
    }
}

impl Biquad {
    /// Create a filter with the given coefficients.
    pub fn new(coeffs: BiquadCoeffs) -> Self {
        Self { coeffs, z1: [0.0; 2], z2: [0.0; 2] }
    }

    /// Replace coefficients (state is preserved for click-free sweeps).
    #[inline]
    pub fn set_coeffs(&mut self, coeffs: BiquadCoeffs) {
        self.coeffs = coeffs;
    }

    /// Current coefficients.
    #[inline]
    pub fn coeffs(&self) -> &BiquadCoeffs {
        &self.coeffs
    }

    /// Clear the filter memory.
    pub fn reset(&mut self) {
        self.z1 = [0.0; 2];
        self.z2 = [0.0; 2];
    }

    /// Process a single sample on channel `ch` (0 or 1).
    #[inline]
    pub fn tick(&mut self, ch: usize, x: f32) -> f32 {
        let c = &self.coeffs;
        let y = c.b0 * x + self.z1[ch];
        self.z1[ch] = c.b1 * x - c.a1 * y + self.z2[ch];
        self.z2[ch] = c.b2 * x - c.a2 * y;
        y
    }

    /// Process an interleaved stereo buffer in place.
    #[inline]
    pub fn process(&mut self, buf: &mut [f32]) {
        for frame in buf.as_chunks_mut::<2>().0.iter_mut() {
            frame[0] = self.tick(0, frame[0]);
            frame[1] = self.tick(1, frame[1]);
        }
    }

    /// Process a mono buffer in place using channel 0 state.
    #[inline]
    pub fn process_mono(&mut self, buf: &mut [f32]) {
        for s in buf.iter_mut() {
            *s = self.tick(0, *s);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn magnitude_at(coeffs: &BiquadCoeffs, freq: f32, sr: f32) -> f32 {
        // Evaluate |H(e^jw)| analytically.
        let w = 2.0 * PI * freq / sr;
        let (s1, c1) = (-w).sin_cos();
        let (s2, c2) = (-2.0 * w).sin_cos();
        let num_re = coeffs.b0 + coeffs.b1 * c1 + coeffs.b2 * c2;
        let num_im = coeffs.b1 * s1 + coeffs.b2 * s2;
        let den_re = 1.0 + coeffs.a1 * c1 + coeffs.a2 * c2;
        let den_im = coeffs.a1 * s1 + coeffs.a2 * s2;
        (num_re * num_re + num_im * num_im).sqrt() / (den_re * den_re + den_im * den_im).sqrt()
    }

    #[test]
    fn lowpass_attenuates_highs() {
        let c = BiquadCoeffs::compute(FilterType::LowPass, 48_000.0, 1_000.0, 0.707);
        assert!(magnitude_at(&c, 100.0, 48_000.0) > 0.95);
        assert!(magnitude_at(&c, 10_000.0, 48_000.0) < 0.05);
    }

    #[test]
    fn highpass_attenuates_lows() {
        let c = BiquadCoeffs::compute(FilterType::HighPass, 48_000.0, 1_000.0, 0.707);
        assert!(magnitude_at(&c, 50.0, 48_000.0) < 0.05);
        assert!(magnitude_at(&c, 10_000.0, 48_000.0) > 0.95);
    }

    #[test]
    fn peaking_gain_matches() {
        let c = BiquadCoeffs::compute(FilterType::Peaking { gain_db: 6.0 }, 48_000.0, 1_000.0, 1.0);
        let m = magnitude_at(&c, 1_000.0, 48_000.0);
        assert!((20.0 * m.log10() - 6.0).abs() < 0.1);
    }

    #[test]
    fn identity_passes_signal() {
        let mut f = Biquad::default();
        let mut buf = vec![0.5, -0.5, 0.25, -0.25];
        f.process(&mut buf);
        assert_eq!(buf, vec![0.5, -0.5, 0.25, -0.25]);
    }
}
