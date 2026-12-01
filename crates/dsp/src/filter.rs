//! Bipolar "DJ filter" knob: low-pass on the left half, high-pass on the right half.

use crate::biquad::{Biquad, BiquadCoeffs, FilterType};

/// Resonant sweepable filter controlled by a single knob in `-1.0..=1.0`.
///
/// * `-1.0` ⇒ low-pass fully closed (~80 Hz)
/// * ` 0.0` ⇒ bypass
/// * `+1.0` ⇒ high-pass fully open (~10 kHz)
///
/// Two cascaded biquads give a 24 dB/oct slope like hardware DJ mixers.
#[derive(Debug, Clone)]
pub struct DjFilter {
    sample_rate: f32,
    stage1: Biquad,
    stage2: Biquad,
    position: f32,
    resonance: f32,
    bypass: bool,
}

impl DjFilter {
    /// Dead zone around the center where the filter is bypassed.
    pub const DEAD_ZONE: f32 = 0.04;

    /// Create a bypassed filter.
    pub fn new(sample_rate: f32) -> Self {
        Self {
            sample_rate,
            stage1: Biquad::default(),
            stage2: Biquad::default(),
            position: 0.0,
            resonance: 0.9,
            bypass: true,
        }
    }

    /// Set knob position in `-1.0..=1.0`.
    pub fn set_position(&mut self, pos: f32) {
        let pos = pos.clamp(-1.0, 1.0);
        if (pos - self.position).abs() < 1e-5 {
            return;
        }
        self.position = pos;
        self.update();
    }

    /// Current knob position.
    pub fn position(&self) -> f32 {
        self.position
    }

    /// Set resonance (Q) in roughly `0.5..=4.0`.
    pub fn set_resonance(&mut self, q: f32) {
        self.resonance = q.clamp(0.5, 4.0);
        self.update();
    }

    fn update(&mut self) {
        let p = self.position;
        if p.abs() < Self::DEAD_ZONE {
            self.bypass = true;
            return;
        }
        self.bypass = false;
        let nyq = self.sample_rate * 0.45;
        let (kind, freq) = if p < 0.0 {
            // Map (-1, -dead) -> (80 Hz, 20 kHz) on a log scale.
            let t = ((-p) - Self::DEAD_ZONE) / (1.0 - Self::DEAD_ZONE); // 0..1
            let f = 20_000.0_f32.min(nyq) * (80.0 / 20_000.0_f32).powf(t);
            (FilterType::LowPass, f)
        } else {
            // Map (dead, 1) -> (20 Hz, 10 kHz).
            let t = (p - Self::DEAD_ZONE) / (1.0 - Self::DEAD_ZONE);
            let f = 20.0 * (10_000.0 / 20.0_f32).powf(t);
            (FilterType::HighPass, f)
        };
        // Resonance grows as the filter closes, but keep the first stage gentle.
        let c1 = BiquadCoeffs::compute(kind, self.sample_rate, freq, 0.707);
        let c2 = BiquadCoeffs::compute(kind, self.sample_rate, freq, self.resonance);
        self.stage1.set_coeffs(c1);
        self.stage2.set_coeffs(c2);
    }

    /// Clear filter memory.
    pub fn reset(&mut self) {
        self.stage1.reset();
        self.stage2.reset();
    }

    /// Process an interleaved stereo buffer in place.
    #[inline]
    pub fn process(&mut self, buf: &mut [f32]) {
        if self.bypass {
            return;
        }
        for frame in buf.as_chunks_mut::<2>().0.iter_mut() {
            for ch in 0..2 {
                let s = self.stage1.tick(ch, frame[ch]);
                frame[ch] = self.stage2.tick(ch, s);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rms(buf: &[f32]) -> f32 {
        (buf.iter().map(|s| s * s).sum::<f32>() / buf.len() as f32).sqrt()
    }

    fn tone(freq: f32, sr: f32, n: usize) -> Vec<f32> {
        (0..n)
            .flat_map(|i| {
                let s = (2.0 * std::f32::consts::PI * freq * i as f32 / sr).sin();
                [s, s]
            })
            .collect()
    }

    #[test]
    fn lowpass_side_kills_highs() {
        let mut f = DjFilter::new(48_000.0);
        f.set_position(-0.9);
        let mut hi = tone(8_000.0, 48_000.0, 24_000);
        f.process(&mut hi);
        assert!(rms(&hi[12_000..]) < 0.01);
    }

    #[test]
    fn highpass_side_kills_lows() {
        let mut f = DjFilter::new(48_000.0);
        f.set_position(0.9);
        let mut lo = tone(60.0, 48_000.0, 48_000);
        f.process(&mut lo);
        assert!(rms(&lo[24_000..]) < 0.02);
    }

    #[test]
    fn center_is_bypass() {
        let mut f = DjFilter::new(48_000.0);
        f.set_position(0.0);
        let orig = tone(1_000.0, 48_000.0, 128);
        let mut buf = orig.clone();
        f.process(&mut buf);
        assert_eq!(buf, orig);
    }
}
