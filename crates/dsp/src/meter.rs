//! Peak / RMS metering with ballistic decay, suitable for UI VU meters.

/// Tracks stereo peak and RMS levels over processed blocks.
#[derive(Debug, Clone, Copy, Default)]
pub struct PeakMeter {
    peak: [f32; 2],
    rms: [f32; 2],
    hold: [f32; 2],
    clip: [bool; 2],
}

impl PeakMeter {
    /// Analyse one interleaved stereo block, updating the held values.
    ///
    /// `decay` is the per-block multiplicative decay for the peak hold (e.g. 0.9).
    pub fn process(&mut self, buf: &mut [f32], decay: f32) {
        let mut peak = [0.0_f32; 2];
        let mut sum_sq = [0.0_f32; 2];
        for frame in buf.as_chunks::<2>().0.iter() {
            for ch in 0..2 {
                let a = frame[ch].abs();
                if a > peak[ch] {
                    peak[ch] = a;
                }
                sum_sq[ch] += frame[ch] * frame[ch];
            }
        }
        let n = (buf.len() / 2).max(1) as f32;
        for ch in 0..2 {
            self.peak[ch] = peak[ch];
            self.rms[ch] = (sum_sq[ch] / n).sqrt();
            self.hold[ch] = (self.hold[ch] * decay).max(peak[ch]);
            if peak[ch] >= 0.999 {
                self.clip[ch] = true;
            }
        }
    }

    /// Instantaneous peak of the last block (linear).
    #[inline]
    pub fn peak(&self) -> [f32; 2] {
        self.peak
    }

    /// Decaying peak hold (linear).
    #[inline]
    pub fn hold(&self) -> [f32; 2] {
        self.hold
    }

    /// RMS of the last block (linear).
    #[inline]
    pub fn rms(&self) -> [f32; 2] {
        self.rms
    }

    /// Whether either channel clipped since the last [`PeakMeter::clear_clip`].
    #[inline]
    pub fn clipped(&self) -> bool {
        self.clip[0] || self.clip[1]
    }

    /// Reset the clip indicator.
    pub fn clear_clip(&mut self) {
        self.clip = [false; 2];
    }
}
