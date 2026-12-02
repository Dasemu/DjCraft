//! Drift-compensating sample-rate conversion for live input (DVS timecode and line input).
//!
//! The capture device and the output device may run at different nominal rates (a 96 kHz
//! interface feeding a 48 kHz engine) and, when they are separate devices, on different
//! clocks that drift apart by up to a few hundred ppm. [`AdaptiveResampler`] converts at a
//! ratio that a [`DriftController`] trims continuously so the buffer between the two callbacks
//! stays at a target level: latency stays bounded and the decoded timecode speed is measured
//! against the output clock.
//!
//! * Interpolation: 4-point cubic Hermite ([`crate::interp::hermite`]), preceded by a
//!   4th-order Butterworth low-pass at 0.45 × the output rate when converting down, so that
//!   content above the output Nyquist frequency does not alias.
//! * Control: the loop of F. Adriaensen, "Controlling adaptive resampling", Linux Audio
//!   Conference 2012: the buffer fill error (in seconds) drives a proportional-integral
//!   controller whose output is the relative ratio correction. The plant is an integrator
//!   (fill rate = clock mismatch − correction), so a PI controller with natural frequency
//!   ωₙ and damping ζ = 0.7 uses `Kp = 2ζωₙ`, `Ki = ωₙ²` and has no steady-state error for a
//!   constant drift (textbook second-order loop; e.g. Franklin, Powell, Emami-Naeini,
//!   *Feedback Control of Dynamic Systems*, §4.2).
//!
//! Both types are real-time safe: no allocation, no locking.

use crate::biquad::{Biquad, BiquadCoeffs, FilterType};
use crate::interp::hermite;

/// Proportional-integral control of the resampling ratio from the buffer fill error.
#[derive(Debug, Clone)]
pub struct DriftController {
    kp: f64,
    ki: f64,
    limit: f64,
    smooth_tau: f64,
    integ: f64,
    err: Option<f64>,
    out: f64,
}

impl DriftController {
    /// Loop natural frequency `bandwidth_hz`, correction limited to ±`limit` (relative).
    pub fn new(bandwidth_hz: f64, limit: f64) -> Self {
        let wn = std::f64::consts::TAU * bandwidth_hz.max(1e-4);
        Self {
            kp: 2.0 * 0.7 * wn,
            ki: wn * wn,
            limit: limit.abs(),
            smooth_tau: 0.25 / bandwidth_hz.max(1e-4) / std::f64::consts::TAU,
            integ: 0.0,
            err: None,
            out: 0.0,
        }
    }

    /// Restart from no correction.
    pub fn reset(&mut self) {
        self.integ = 0.0;
        self.err = None;
        self.out = 0.0;
    }

    /// Feed the fill error (buffered − target, in seconds of input) measured `dt` seconds
    /// after the previous one. Returns the ratio correction: positive means "consume faster".
    pub fn update(&mut self, error_secs: f64, dt: f64) -> f64 {
        if !error_secs.is_finite() || !dt.is_finite() || dt <= 0.0 {
            return self.out;
        }
        let a = 1.0 - (-dt / self.smooth_tau).exp();
        let e = match self.err {
            Some(prev) => prev + a * (error_secs - prev),
            None => error_secs,
        };
        self.err = Some(e);
        let p = self.kp * e;
        let candidate = self.integ + self.ki * e * dt;
        // Anti-windup: integrate only while the output is not limited.
        if (p + candidate).abs() <= self.limit {
            self.integ = candidate;
        }
        self.out = (p + self.integ).clamp(-self.limit, self.limit);
        self.out
    }

    /// Current correction.
    pub fn correction(&self) -> f64 {
        self.out
    }

    /// Smoothed fill error (seconds).
    pub fn error(&self) -> f64 {
        self.err.unwrap_or(0.0)
    }
}

/// Variable-ratio resampler for `C`-channel frames, pulled one output frame at a time.
///
/// ```text
/// for each output frame:
///     while r.needs_input() { r.push(next_input_frame) }
///     out = r.produce()
/// ```
#[derive(Debug, Clone)]
pub struct AdaptiveResampler<const C: usize> {
    hist: [[f32; C]; 4],
    frac: f64,
    nominal: f64,
    step: f64,
    aa: Option<[[Biquad; 2]; C]>,
}

impl<const C: usize> Default for AdaptiveResampler<C> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const C: usize> AdaptiveResampler<C> {
    /// A 1:1 resampler.
    pub fn new() -> Self {
        Self { hist: [[0.0; C]; 4], frac: 0.0, nominal: 1.0, step: 1.0, aa: None }
    }

    /// Set the nominal input and output rates (resets the correction).
    pub fn set_rates(&mut self, in_rate: u32, out_rate: u32) {
        let (i, o) = (in_rate.max(1) as f64, out_rate.max(1) as f64);
        self.nominal = i / o;
        self.step = self.nominal;
        self.aa = if in_rate > out_rate {
            let fc = (0.45 * o) as f32;
            let sr = i as f32;
            let s1 = Biquad::new(BiquadCoeffs::compute(FilterType::LowPass, sr, fc, 0.541));
            let s2 = Biquad::new(BiquadCoeffs::compute(FilterType::LowPass, sr, fc, 1.307));
            Some([[s1, s2]; C])
        } else {
            None
        };
    }

    /// Nominal input frames per output frame.
    pub fn nominal_ratio(&self) -> f64 {
        self.nominal
    }

    /// Apply a relative correction to the nominal ratio (+0.001 = consume 0.1 % faster).
    pub fn set_correction(&mut self, corr: f64) {
        if corr.is_finite() {
            self.step = self.nominal * (1.0 + corr);
        }
    }

    /// Input frames consumed per output frame now.
    pub fn step(&self) -> f64 {
        self.step
    }

    /// Clear the history (after an underrun or a skip).
    pub fn reset(&mut self) {
        self.hist = [[0.0; C]; 4];
        self.frac = 0.0;
        if let Some(aa) = self.aa.as_mut() {
            aa.iter_mut().flatten().for_each(Biquad::reset);
        }
    }

    /// Whether the next output frame needs another input frame first.
    #[inline]
    pub fn needs_input(&self) -> bool {
        self.frac >= 1.0
    }

    /// Feed one input frame.
    #[inline]
    pub fn push(&mut self, mut frame: [f32; C]) {
        if let Some(aa) = self.aa.as_mut() {
            for (x, f) in frame.iter_mut().zip(aa.iter_mut()) {
                let y = f[0].tick(0, *x);
                *x = f[1].tick(0, y);
            }
        }
        self.hist = [self.hist[1], self.hist[2], self.hist[3], frame];
        self.frac -= 1.0;
    }

    /// Next output frame.
    #[inline]
    pub fn produce(&mut self) -> [f32; C] {
        let t = self.frac.clamp(0.0, 1.0) as f32;
        let h = &self.hist;
        let out = std::array::from_fn(|c| hermite(h[0][c], h[1][c], h[2][c], h[3][c], t));
        self.frac += self.step;
        out
    }

    /// The last interpolated input frame without advancing (for holding on underrun).
    pub fn current(&self) -> [f32; C] {
        let t = self.frac.clamp(0.0, 1.0) as f32;
        let h = &self.hist;
        std::array::from_fn(|c| hermite(h[0][c], h[1][c], h[2][c], h[3][c], t))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::TAU;

    /// Convert a sine and compare it with the ideal sine at the output rate.
    fn conversion_error(in_rate: u32, out_rate: u32, hz: f64) -> f64 {
        let mut r = AdaptiveResampler::<1>::new();
        r.set_rates(in_rate, out_rate);
        let mut n_in = 0u64;
        let mut worst: f64 = 0.0;
        for n in 0..out_rate as u64 {
            while r.needs_input() {
                let x = (TAU * hz * n_in as f64 / in_rate as f64).sin() as f32;
                r.push([x]);
                n_in += 1;
            }
            let y = r.produce()[0] as f64;
            if n > out_rate as u64 / 10 && r.aa.is_none() {
                // Output n reads input position n·step − 3 (the Hermite window trails the input).
                let t = n as f64 / out_rate as f64 - 3.0 / in_rate as f64;
                let ideal = (TAU * hz * t).sin();
                worst = worst.max((y - ideal).abs());
            }
        }
        worst
    }

    #[test]
    fn upsampling_follows_the_ideal_signal() {
        for (i, o) in [(44_100, 48_000), (48_000, 48_000), (32_000, 96_000)] {
            let e = conversion_error(i, o, 2000.0);
            assert!(e < 0.01, "{i} → {o}: error {e}");
        }
    }

    #[test]
    fn controller_absorbs_drift_with_bounded_fill() {
        // Plant: the fill (seconds) integrates the clock mismatch minus the correction.
        for drift in [0.005, -0.005, 0.0002] {
            let mut c = DriftController::new(0.2, 0.02);
            let dt = 256.0 / 48_000.0;
            let mut fill = 0.0f64;
            let mut worst: f64 = 0.0;
            for i in 0..(60.0 / dt) as usize {
                let u = c.update(fill, dt);
                fill += (drift - u) * dt;
                worst = worst.max(fill.abs());
                if i as f64 * dt > 20.0 {
                    assert!((u - drift).abs() < drift.abs() * 0.02 + 1e-6, "drift {drift}: u {u}");
                }
            }
            assert!(worst < 0.01, "drift {drift}: fill error reached {worst} s");
        }
    }
}
