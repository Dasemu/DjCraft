//! Small numeric helpers shared across the DSP crate.

/// Convert decibels to a linear amplitude factor.
#[inline]
pub fn db_to_lin(db: f32) -> f32 {
    10.0_f32.powf(db / 20.0)
}

/// Convert a linear amplitude factor to decibels (floored at -120 dB).
#[inline]
pub fn lin_to_db(lin: f32) -> f32 {
    if lin <= 1e-6 {
        -120.0
    } else {
        20.0 * lin.log10()
    }
}

/// Clamp helper for `f32` that is `const`-friendly and branch-light.
#[inline]
pub fn clampf(x: f32, lo: f32, hi: f32) -> f32 {
    if x < lo {
        lo
    } else if x > hi {
        hi
    } else {
        x
    }
}

/// Linear interpolation.
#[inline]
pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Crossfader curve shapes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CrossfaderCurve {
    /// Equal-power (constant loudness) blend, best for smooth mixes.
    EqualPower,
    /// Linear blend.
    Linear,
    /// Scratch/cut curve: full volume for most of the travel, sharp cut at the edges.
    Sharp,
}

/// Compute the (left, right) gains for a crossfader position in `0.0..=1.0`
/// (0 = fully left deck, 1 = fully right deck).
pub fn crossfader_gains(pos: f32, curve: CrossfaderCurve) -> (f32, f32) {
    let p = clampf(pos, 0.0, 1.0);
    match curve {
        CrossfaderCurve::Linear => (1.0 - p, p),
        CrossfaderCurve::EqualPower => {
            let a = p * std::f32::consts::FRAC_PI_2;
            (a.cos(), a.sin())
        }
        CrossfaderCurve::Sharp => {
            // Both at unity until the last 5% on each side.
            let l = clampf((1.0 - p) / 0.05, 0.0, 1.0);
            let r = clampf(p / 0.05, 0.0, 1.0);
            (l, r)
        }
    }
}

/// One-pole parameter smoother to avoid zipper noise when knobs move.
#[derive(Debug, Clone, Copy)]
pub struct Smoother {
    current: f32,
    target: f32,
    coeff: f32,
}

impl Smoother {
    /// Create a smoother with a time constant in milliseconds.
    pub fn new(initial: f32, time_ms: f32, sample_rate: f32) -> Self {
        let mut s = Self { current: initial, target: initial, coeff: 0.0 };
        s.set_time(time_ms, sample_rate);
        s
    }

    /// Change the smoothing time constant.
    pub fn set_time(&mut self, time_ms: f32, sample_rate: f32) {
        let samples = (time_ms * 0.001 * sample_rate).max(1.0);
        self.coeff = (-1.0 / samples).exp();
    }

    /// Set the value the smoother will move towards.
    #[inline]
    pub fn set_target(&mut self, target: f32) {
        self.target = target;
    }

    /// Jump immediately to a value.
    #[inline]
    pub fn reset(&mut self, value: f32) {
        self.current = value;
        self.target = value;
    }

    /// Current (smoothed) value without advancing.
    #[inline]
    pub fn value(&self) -> f32 {
        self.current
    }

    /// Target value.
    #[inline]
    pub fn target(&self) -> f32 {
        self.target
    }

    /// Advance one sample and return the new value.
    #[inline]
    pub fn tick(&mut self) -> f32 {
        self.current = self.target + (self.current - self.target) * self.coeff;
        if (self.current - self.target).abs() < 1e-6 {
            self.current = self.target;
        }
        self.current
    }

    /// Advance by `n` samples at once (used when applying one gain per block).
    #[inline]
    pub fn advance(&mut self, n: usize) -> f32 {
        let c = self.coeff.powi(n as i32);
        self.current = self.target + (self.current - self.target) * c;
        if (self.current - self.target).abs() < 1e-6 {
            self.current = self.target;
        }
        self.current
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn db_roundtrip() {
        for db in [-60.0, -12.0, 0.0, 6.0] {
            assert!((lin_to_db(db_to_lin(db)) - db).abs() < 1e-3);
        }
    }

    #[test]
    fn equal_power_is_unity_at_center() {
        let (l, r) = crossfader_gains(0.5, CrossfaderCurve::EqualPower);
        assert!((l * l + r * r - 1.0).abs() < 1e-5);
        assert!((l - r).abs() < 1e-6);
    }

    #[test]
    fn smoother_converges() {
        let mut s = Smoother::new(0.0, 5.0, 48_000.0);
        s.set_target(1.0);
        for _ in 0..48_000 {
            s.tick();
        }
        assert!((s.value() - 1.0).abs() < 1e-4);
    }
}
