//! Three-band DJ isolator EQ (low / mid / high) with full kill.

use crate::biquad::{Biquad, BiquadCoeffs, FilterType};
use crate::util::db_to_lin;

/// Gain below which a band is treated as fully killed (dB).
pub const KILL_DB: f32 = -60.0;
/// Maximum boost per band (dB).
pub const MAX_BOOST_DB: f32 = 9.0;

/// Low shelf / peaking mid / high shelf EQ tuned for DJ mixing.
///
/// Band gains are expressed in dB in `KILL_DB..=MAX_BOOST_DB`. The mid band uses a
/// wide peaking filter so that killing all three bands produces near silence, which
/// is how DJ mixers behave.
#[derive(Debug, Clone)]
pub struct ThreeBandEq {
    sample_rate: f32,
    low: Biquad,
    mid: Biquad,
    high: Biquad,
    gains_db: [f32; 3],
    bypass: bool,
    low_freq: f32,
    mid_freq: f32,
    high_freq: f32,
}

impl ThreeBandEq {
    /// Create a flat EQ for the given sample rate.
    pub fn new(sample_rate: f32) -> Self {
        let mut eq = Self {
            sample_rate,
            low: Biquad::default(),
            mid: Biquad::default(),
            high: Biquad::default(),
            gains_db: [0.0; 3],
            bypass: true,
            low_freq: 250.0,
            mid_freq: 1_000.0,
            high_freq: 4_000.0,
        };
        eq.update();
        eq
    }

    /// Set the three band gains in dB (low, mid, high).
    pub fn set_gains_db(&mut self, low: f32, mid: f32, high: f32) {
        let clamp = |g: f32| g.clamp(KILL_DB, MAX_BOOST_DB);
        let new = [clamp(low), clamp(mid), clamp(high)];
        if new != self.gains_db {
            self.gains_db = new;
            self.update();
        }
    }

    /// Current band gains in dB.
    pub fn gains_db(&self) -> [f32; 3] {
        self.gains_db
    }

    /// Change the crossover frequencies.
    pub fn set_frequencies(&mut self, low: f32, mid: f32, high: f32) {
        self.low_freq = low;
        self.mid_freq = mid;
        self.high_freq = high;
        self.update();
    }

    fn update(&mut self) {
        self.bypass = self.gains_db.iter().all(|g| g.abs() < 0.01);
        self.low.set_coeffs(BiquadCoeffs::compute(
            FilterType::LowShelf { gain_db: self.gains_db[0] },
            self.sample_rate,
            self.low_freq,
            0.707,
        ));
        self.mid.set_coeffs(BiquadCoeffs::compute(
            FilterType::Peaking { gain_db: self.gains_db[1] },
            self.sample_rate,
            self.mid_freq,
            0.5,
        ));
        self.high.set_coeffs(BiquadCoeffs::compute(
            FilterType::HighShelf { gain_db: self.gains_db[2] },
            self.sample_rate,
            self.high_freq,
            0.707,
        ));
    }

    /// Reset filter memory.
    pub fn reset(&mut self) {
        self.low.reset();
        self.mid.reset();
        self.high.reset();
    }

    /// Process an interleaved stereo buffer in place.
    #[inline]
    pub fn process(&mut self, buf: &mut [f32]) {
        if self.bypass {
            return;
        }
        for frame in buf.as_chunks_mut::<2>().0.iter_mut() {
            for ch in 0..2 {
                let mut s = frame[ch];
                s = self.low.tick(ch, s);
                s = self.mid.tick(ch, s);
                s = self.high.tick(ch, s);
                frame[ch] = s;
            }
        }
    }

    /// Linear gain equivalent of a dB value (helper for UI).
    pub fn lin(db: f32) -> f32 {
        db_to_lin(db)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rms(buf: &[f32]) -> f32 {
        (buf.iter().map(|s| s * s).sum::<f32>() / buf.len() as f32).sqrt()
    }

    fn tone(freq: f32, sr: f32, n: usize) -> Vec<f32> {
        let mut v = Vec::with_capacity(n * 2);
        for i in 0..n {
            let s = (2.0 * std::f32::consts::PI * freq * i as f32 / sr).sin();
            v.push(s);
            v.push(s);
        }
        v
    }

    #[test]
    fn low_kill_removes_bass_keeps_highs() {
        let sr = 48_000.0;
        let mut eq = ThreeBandEq::new(sr);
        eq.set_gains_db(KILL_DB, 0.0, 0.0);
        let mut bass = tone(60.0, sr, 48_000);
        let mut hi = tone(8_000.0, sr, 48_000);
        eq.process(&mut bass);
        eq.reset();
        eq.process(&mut hi);
        assert!(rms(&bass[24_000..]) < 0.02, "bass rms {}", rms(&bass[24_000..]));
        assert!(rms(&hi[24_000..]) > 0.6, "hi rms {}", rms(&hi[24_000..]));
    }

    #[test]
    fn flat_eq_is_bypassed() {
        let mut eq = ThreeBandEq::new(48_000.0);
        let orig = tone(440.0, 48_000.0, 256);
        let mut buf = orig.clone();
        eq.process(&mut buf);
        assert_eq!(buf, orig);
    }
}
