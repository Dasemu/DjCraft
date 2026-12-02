//! Timecode vinyl / CD decoding for DVS (digital vinyl system) control.
//!
//! A control record carries a stereo sine carrier whose two channels are in
//! quadrature (90° apart). Seen as a point `(L, R)` the signal rotates around the
//! origin: the rotation rate is the carrier frequency (proportional to platter
//! speed) and the rotation sense is the playing direction.
//!
//! [`TimecodeDecoder`] recovers a signed speed ratio (1.0 = nominal speed forwards)
//! in *relative* mode:
//!
//! 1. optional channel swap / phase inversion,
//! 2. DC blocker,
//! 3. 4th-order low-pass band limit (a little above the 4× carrier) and a
//!    2nd-order high-pass that tracks the decoded carrier (removes 50/60 Hz hum
//!    and rumble at normal speed, opens down to 10 Hz when the record is slow),
//! 4. per-channel automatic gain normalisation (fixes channel imbalance and lets
//!    quiet phono-level signals decode like line level),
//! 5. phase tracking with `atan2(R, L)`, unwrapping and differentiation,
//! 6. a critically damped two-pole smoother whose time constant adapts to the
//!    carrier (≈ two carrier cycles: ~2 ms at 1 kHz, longer when slow),
//! 7. a signal gate with hysteresis based on input level *and* rotation quality
//!    (a clean quadrature carrier has a constant radius; noise, hum and a lifted
//!    needle do not), so silence and noise give "no signal" and speed 0.
//!
//! Absolute position is decoded only for DjCraft's own, openly specified signal
//! ([`TimecodeFormat::DjCraft`], see [`crate::timecode_position`]); the position codes of
//! commercial control records are not publicly specified and are not decoded.
//!
//! [`TimecodeGenerator`] synthesises a carrier following any speed curve; it is
//! used by the tests and can drive a calibration view.
//!
//! Everything here is real-time safe: no allocation in `process`.

use crate::biquad::{Biquad, BiquadCoeffs, FilterType};
use crate::timecode_position::{PositionDecoder, PositionStatus};
use std::f64::consts::PI;

/// Known timecode carrier formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TimecodeFormat {
    /// 1000 Hz carrier, compatible with Serato Control Vinyl CV02 records.
    #[default]
    SeratoCv02,
    /// 2000 Hz carrier, compatible with Traktor Scratch MK1 records.
    TraktorMk1,
    /// 2500 Hz carrier, compatible with Traktor Scratch MK2 records.
    TraktorMk2,
    /// 1300 Hz carrier, compatible with MixVibes DVS records.
    MixVibes,
    /// User-defined carrier frequency ([`TimecodeConfig::custom_hz`]).
    Custom,
    /// DjCraft timecode: 2000 Hz carrier with an absolute position code
    /// ([`crate::timecode_position`]).
    DjCraft,
}

impl TimecodeFormat {
    /// All formats, in UI order.
    pub const ALL: [TimecodeFormat; 6] = [
        TimecodeFormat::DjCraft,
        TimecodeFormat::SeratoCv02,
        TimecodeFormat::TraktorMk1,
        TimecodeFormat::TraktorMk2,
        TimecodeFormat::MixVibes,
        TimecodeFormat::Custom,
    ];

    /// Carrier frequency at 33⅓ rpm (`None` for [`TimecodeFormat::Custom`]).
    pub fn carrier_hz(self) -> Option<f32> {
        match self {
            TimecodeFormat::SeratoCv02 => Some(1000.0),
            TimecodeFormat::TraktorMk1 => Some(2000.0),
            TimecodeFormat::TraktorMk2 => Some(2500.0),
            TimecodeFormat::MixVibes => Some(1300.0),
            TimecodeFormat::Custom => None,
            TimecodeFormat::DjCraft => Some(crate::timecode_position::CARRIER_HZ as f32),
        }
    }

    /// Human readable name.
    pub fn label(self) -> &'static str {
        match self {
            TimecodeFormat::SeratoCv02 => "1 kHz (Serato CV02 compatible)",
            TimecodeFormat::TraktorMk1 => "2 kHz (Traktor Scratch MK1 compatible)",
            TimecodeFormat::TraktorMk2 => "2.5 kHz (Traktor Scratch MK2 compatible)",
            TimecodeFormat::MixVibes => "1.3 kHz (MixVibes DVS compatible)",
            TimecodeFormat::Custom => "Custom frequency",
            TimecodeFormat::DjCraft => "DjCraft timecode, 2 kHz (relative and absolute)",
        }
    }

    /// Stable identifier used in config files.
    pub fn id(self) -> &'static str {
        match self {
            TimecodeFormat::SeratoCv02 => "serato_cv02",
            TimecodeFormat::TraktorMk1 => "traktor_mk1",
            TimecodeFormat::TraktorMk2 => "traktor_mk2",
            TimecodeFormat::MixVibes => "mixvibes",
            TimecodeFormat::Custom => "custom",
            TimecodeFormat::DjCraft => "djcraft_v1",
        }
    }

    /// Whether the signal carries an absolute position code (absolute mode possible).
    pub fn has_position_code(self) -> bool {
        self == TimecodeFormat::DjCraft
    }

    /// Parse an identifier from [`TimecodeFormat::id`] (unknown → Serato).
    pub fn from_id(s: &str) -> TimecodeFormat {
        Self::ALL.into_iter().find(|f| f.id() == s).unwrap_or_default()
    }
}

/// Reference turntable speed of the control record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TimecodeRpm {
    /// 33⅓ rpm.
    #[default]
    Rpm33,
    /// 45 rpm (carrier is 1.35× the 33⅓ value).
    Rpm45,
}

impl TimecodeRpm {
    /// Multiplier applied to the 33⅓ rpm carrier frequency.
    pub fn factor(self) -> f32 {
        match self {
            TimecodeRpm::Rpm33 => 1.0,
            TimecodeRpm::Rpm45 => 45.0 / (100.0 / 3.0),
        }
    }
}

/// Decoder settings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TimecodeConfig {
    /// Carrier format.
    pub format: TimecodeFormat,
    /// Carrier frequency at 33⅓ rpm for [`TimecodeFormat::Custom`].
    pub custom_hz: f32,
    /// Reference speed.
    pub rpm: TimecodeRpm,
    /// Swap left and right input channels (reverses the direction).
    pub swap: bool,
    /// Invert the polarity of the right channel (reverses the direction; fixes a
    /// cartridge or preamp wired with one channel out of phase).
    pub invert: bool,
    /// Input level (RMS dBFS) above which a carrier may be accepted.
    pub threshold_db: f32,
}

impl Default for TimecodeConfig {
    fn default() -> Self {
        Self {
            format: TimecodeFormat::SeratoCv02,
            custom_hz: 1000.0,
            rpm: TimecodeRpm::Rpm33,
            swap: false,
            invert: false,
            threshold_db: -54.0,
        }
    }
}

impl TimecodeConfig {
    /// Nominal carrier frequency in Hz (speed 1.0).
    pub fn nominal_hz(&self) -> f32 {
        let base = self.format.carrier_hz().unwrap_or(self.custom_hz).clamp(100.0, 10_000.0);
        base * self.rpm.factor()
    }
}

/// Hysteresis between the "signal on" and "signal off" level thresholds (dB).
const LEVEL_HYSTERESIS_DB: f32 = 6.0;
/// Rotation-quality limits (coefficient of variation of the normalised radius).
const CV_ON: f32 = 0.25;
const CV_OFF: f32 = 0.42;
/// Highest speed ratio the band limit is designed for.
const MAX_SPEED: f32 = 4.5;
/// Tracking high-pass cutoff as a fraction of the decoded carrier frequency.
const HP_TRACK: f64 = 0.25;
/// Smoothing time constant in carrier cycles, and its limits in seconds.
const SMOOTH_CYCLES: f64 = 1.0;
const SMOOTH_MIN_S: f64 = 0.0005;
const SMOOTH_MAX_S: f64 = 0.004;
/// Normalised radius (1.0 for a clean carrier) below which the estimate is held.
const RAD_HOLD: f32 = 0.5;
/// Samples between coefficient updates.
const UPDATE_EVERY: u32 = 16;

#[inline]
fn one_pole(tau_s: f64, sr: f64) -> f64 {
    1.0 - (-1.0 / (tau_s * sr).max(1.0)).exp()
}

/// Phase (radians) of a biquad at normalised angular frequency `w`.
fn biquad_phase(c: &BiquadCoeffs, w: f64) -> f64 {
    let (s1, c1) = w.sin_cos();
    let (s2, c2) = (2.0 * w).sin_cos();
    let (b0, b1, b2, a1, a2) = (c.b0 as f64, c.b1 as f64, c.b2 as f64, c.a1 as f64, c.a2 as f64);
    let num = (b0 + b1 * c1 + b2 * c2, -(b1 * s1 + b2 * s2));
    let den = (1.0 + a1 * c1 + a2 * c2, -(a1 * s1 + a2 * s2));
    num.1.atan2(num.0) - den.1.atan2(den.0)
}

/// Relative-mode timecode decoder for one stereo input (one deck).
#[derive(Debug, Clone)]
pub struct TimecodeDecoder {
    sr: f64,
    cfg: TimecodeConfig,
    nominal_hz: f64,

    // pre-processing
    dc_r: f32,
    dc_x1: [f32; 2],
    dc_y1: [f32; 2],
    lp1: Biquad,
    lp2: Biquad,
    hp: Biquad,
    hp_fc: f64,

    // levels
    level_ms: f32,
    level_a: f32,
    agc_ms: [f32; 2],
    agc_a: f32,
    agc_fast: [f32; 2],
    agc_fast_a: f32,
    agc_floor: f32,

    // rotation quality
    r_mean: f32,
    r2_mean: f32,
    q_a: f32,
    rad_fast: f32,
    rad_a: f32,

    // phase / frequency (Hz, signed)
    prev_phase: f64,
    fast: f64,
    fast_a: f64,
    s1: f64,
    s2: f64,
    smooth_a: f64,
    counter: u32,

    // gate
    signal: bool,
    on_count: u32,
    off_count: u32,
    on_hold: u32,
    off_hold: u32,

    speed: f64,
    last_good_speed: f64,
    scope: (f32, f32),

    // absolute position (DjCraft signal only)
    unwrapped: f64,
    env_delay: f64,
    cv_on: f32,
    cv_off: f32,
    position: PositionDecoder,
}

impl TimecodeDecoder {
    /// Create a decoder for `sample_rate`.
    pub fn new(sample_rate: u32, cfg: TimecodeConfig) -> Self {
        let sr = sample_rate.max(8000) as f64;
        let mut d = Self {
            sr,
            cfg,
            nominal_hz: cfg.nominal_hz() as f64,
            dc_r: 1.0 - (2.0 * PI * 5.0 / sr) as f32,
            dc_x1: [0.0; 2],
            dc_y1: [0.0; 2],
            lp1: Biquad::default(),
            lp2: Biquad::default(),
            hp: Biquad::default(),
            hp_fc: 10.0,
            level_ms: 0.0,
            level_a: one_pole(0.005, sr) as f32,
            agc_ms: [0.0; 2],
            agc_a: one_pole(0.08, sr) as f32,
            agc_fast: [0.0; 2],
            agc_fast_a: one_pole(0.004, sr) as f32,
            agc_floor: 0.0,
            r_mean: 0.0,
            r2_mean: 0.0,
            q_a: one_pole(0.004, sr) as f32,
            rad_fast: 0.0,
            rad_a: one_pole(0.0003, sr) as f32,
            prev_phase: 0.0,
            fast: 0.0,
            fast_a: one_pole(0.002, sr),
            s1: 0.0,
            s2: 0.0,
            smooth_a: one_pole(SMOOTH_MAX_S, sr),
            counter: 0,
            signal: false,
            on_count: 0,
            off_count: 0,
            on_hold: (0.005 * sr) as u32,
            off_hold: (0.003 * sr) as u32,
            speed: 0.0,
            last_good_speed: 0.0,
            scope: (0.0, 0.0),
            unwrapped: 0.0,
            env_delay: 0.0,
            cv_on: CV_ON,
            cv_off: CV_OFF,
            position: PositionDecoder::new(),
        };
        d.set_config(cfg);
        d
    }

    /// Change the settings (keeps the filter state; cheap, RT-safe).
    pub fn set_config(&mut self, cfg: TimecodeConfig) {
        self.cfg = cfg;
        self.nominal_hz = cfg.nominal_hz() as f64;
        let sr = self.sr as f32;
        let lp_fc = (self.nominal_hz as f32 * MAX_SPEED * 1.25).min(sr * 0.45);
        // Two Butterworth sections → 4th-order Butterworth-like low-pass.
        self.lp1.set_coeffs(BiquadCoeffs::compute(FilterType::LowPass, sr, lp_fc, 0.541));
        self.lp2.set_coeffs(BiquadCoeffs::compute(FilterType::LowPass, sr, lp_fc, 1.307));
        self.update_hp(true);
        // AGC never amplifies by more than the gate threshold would allow.
        let off_lin = 10f32.powf((cfg.threshold_db - LEVEL_HYSTERESIS_DB - 6.0) / 10.0);
        self.agc_floor = off_lin;
        // The position code's amplitude keying varies the radius by itself: widen the rotation
        // quality limits by its coefficient of variation (levels 1 and 0.75, equally likely).
        let am_cv = if cfg.format.has_position_code() {
            let z = crate::timecode_position::ZERO_LEVEL;
            (1.0 - z) / (1.0 + z)
        } else {
            0.0
        };
        self.cv_on = (CV_ON * CV_ON + am_cv * am_cv).sqrt();
        self.cv_off = (CV_OFF * CV_OFF + am_cv * am_cv).sqrt();
    }

    /// Current settings.
    pub fn config(&self) -> TimecodeConfig {
        self.cfg
    }

    /// Clear all state (e.g. when the input is re-routed).
    pub fn reset(&mut self) {
        let cfg = self.cfg;
        *self = Self::new(self.sr as u32, cfg);
    }

    /// Nominal carrier frequency in Hz.
    pub fn nominal_hz(&self) -> f64 {
        self.nominal_hz
    }

    /// Decoded speed ratio (signed; 0 when there is no signal).
    #[inline]
    pub fn speed(&self) -> f64 {
        self.speed
    }

    /// Last speed decoded while the signal was valid (for stop ramps).
    #[inline]
    pub fn last_good_speed(&self) -> f64 {
        self.last_good_speed
    }

    /// Whether a valid carrier is present.
    #[inline]
    pub fn signal(&self) -> bool {
        self.signal
    }

    /// Input level in dBFS (RMS of both channels, after DC removal).
    pub fn level_db(&self) -> f32 {
        10.0 * (self.level_ms.max(1e-12)).log10()
    }

    /// Rotation quality 0..1 (1 = perfect quadrature carrier).
    pub fn quality(&self) -> f32 {
        (1.0 - self.cv() / 0.5).clamp(0.0, 1.0)
    }

    /// Last input sample, DC-free and gain-normalised but not imbalance-corrected:
    /// the point to plot on an X/Y scope (≈ unit circle for a good signal).
    #[inline]
    pub fn scope_point(&self) -> (f32, f32) {
        self.scope
    }

    fn cv(&self) -> f32 {
        if self.r_mean <= 1e-9 {
            return 1.0;
        }
        let var = (self.r2_mean - self.r_mean * self.r_mean).max(0.0);
        var.sqrt() / self.r_mean
    }

    fn update_hp(&mut self, force: bool) {
        let est = self.s2.abs().max(self.fast.abs());
        let fc = (est * HP_TRACK).clamp(10.0, self.nominal_hz * 0.6);
        if force || (fc - self.hp_fc).abs() > self.hp_fc * 0.05 {
            self.hp_fc = fc;
            self.hp.set_coeffs(BiquadCoeffs::compute(FilterType::HighPass, self.sr as f32, fc as f32, 0.707));
        }
    }

    /// The band-limiting filters delay the amplitude envelope by their group delay but the
    /// carrier phase by their phase delay. Seen on the decoder's phase axis the position code's
    /// level changes therefore lag by `2πf (τ_group − τ_phase)` in the direction of travel;
    /// computed here from the filters' own coefficients at the current carrier frequency.
    fn update_envelope_delay(&mut self) {
        let f = self.s2.abs().max(self.fast.abs()).max(1.0);
        let phase = |hz: f64| {
            let w = 2.0 * PI * hz / self.sr;
            [self.lp1.coeffs(), self.lp2.coeffs(), self.hp.coeffs()]
                .iter()
                .map(|c| biquad_phase(c, w))
                .sum::<f64>()
        };
        let eps = 0.01;
        let (p0, p1, p2) = (phase(f * (1.0 - eps)), phase(f), phase(f * (1.0 + eps)));
        let wrap = |d: f64| (d + PI).rem_euclid(2.0 * PI) - PI;
        let slope = wrap(p2 - p0) / (2.0 * eps); // f · dφ/df
        let d = p1 - slope;
        if d.is_finite() {
            self.env_delay = d;
        }
    }

    fn update_smoothing(&mut self) {
        let est = self.s2.abs().max(self.fast.abs()).max(1.0);
        let tau = (SMOOTH_CYCLES / est).clamp(SMOOTH_MIN_S, SMOOTH_MAX_S);
        self.smooth_a = one_pole(tau, self.sr);
    }

    /// Process one stereo sample. Returns the current speed.
    #[inline]
    pub fn process_sample(&mut self, l: f32, r: f32) -> f64 {
        let (mut l, mut r) = if self.cfg.swap { (r, l) } else { (l, r) };
        if self.cfg.invert {
            r = -r;
        }
        if !l.is_finite() {
            l = 0.0;
        }
        if !r.is_finite() {
            r = 0.0;
        }

        // DC blocker.
        let mut x = [l, r];
        for (c, v) in x.iter_mut().enumerate() {
            let y = *v - self.dc_x1[c] + self.dc_r * self.dc_y1[c];
            self.dc_x1[c] = *v;
            self.dc_y1[c] = y;
            *v = y;
        }

        // Raw level (before the tracking filters so the gate cannot lock itself out).
        let ms = 0.5 * (x[0] * x[0] + x[1] * x[1]);
        self.level_ms += self.level_a * (ms - self.level_ms);

        // Band limit.
        for (c, v) in x.iter_mut().enumerate() {
            let y = self.lp1.tick(c, *v);
            let y = self.lp2.tick(c, y);
            *v = self.hp.tick(c, y);
        }

        // Per-channel gain normalisation.
        let mut n = [0.0f32; 2];
        for c in 0..2 {
            // Fast attack when the level jumps up (needle drop): the slow normaliser would
            // otherwise take tens of milliseconds to settle before the gate can open.
            self.agc_fast[c] += self.agc_fast_a * (x[c] * x[c] - self.agc_fast[c]);
            let a = if self.agc_fast[c] > 2.0 * self.agc_ms[c] { self.agc_fast_a } else { self.agc_a };
            self.agc_ms[c] += a * (x[c] * x[c] - self.agc_ms[c]);
            let g = 1.0 / (self.agc_ms[c].max(self.agc_floor) * 2.0).sqrt();
            n[c] = x[c] * g;
        }
        let common = 1.0 / ((self.agc_ms[0] + self.agc_ms[1]).max(self.agc_floor)).sqrt();
        self.scope = ((x[0] * common).clamp(-2.0, 2.0), (x[1] * common).clamp(-2.0, 2.0));

        // Rotation quality: radius of a quadrature carrier is constant.
        let rad = (n[0] * n[0] + n[1] * n[1]).sqrt();
        self.r_mean += self.q_a * (rad - self.r_mean);
        self.r2_mean += self.q_a * (rad * rad - self.r2_mean);

        // Phase → instantaneous frequency.
        let phase = (n[1] as f64).atan2(n[0] as f64);
        let mut dphi = phase - self.prev_phase;
        self.prev_phase = phase;
        if dphi > PI {
            dphi -= 2.0 * PI;
        } else if dphi < -PI {
            dphi += 2.0 * PI;
        }
        self.unwrapped += dphi;
        // A collapsing radius means the carrier vanished faster than the gain
        // normalisation can follow (needle lift, dropout): hold the estimate
        // instead of differentiating filter ring-down.
        self.rad_fast += self.rad_a * (rad - self.rad_fast);
        if rad > RAD_HOLD && self.rad_fast > RAD_HOLD {
            let inst = dphi * self.sr / (2.0 * PI);
            self.fast += self.fast_a * (inst - self.fast);
            self.s1 += self.smooth_a * (inst - self.s1);
            self.s2 += self.smooth_a * (self.s1 - self.s2);
        }

        self.counter += 1;
        if self.counter >= UPDATE_EVERY {
            self.counter = 0;
            self.update_smoothing();
            self.update_hp(false);
            if self.cfg.format.has_position_code() {
                self.update_envelope_delay();
            }
        }

        // Gate with hysteresis.
        let level_db = 10.0 * self.level_ms.max(1e-12).log10();
        let cv = self.cv();
        if self.signal {
            let bad = level_db < self.cfg.threshold_db - LEVEL_HYSTERESIS_DB || cv > self.cv_off;
            if bad {
                self.off_count += 1;
                if self.off_count >= self.off_hold {
                    self.signal = false;
                    self.on_count = 0;
                }
            } else {
                self.off_count = 0;
            }
        } else {
            let good = level_db > self.cfg.threshold_db && cv < self.cv_on;
            if good {
                self.on_count += 1;
                if self.on_count >= self.on_hold {
                    self.signal = true;
                    self.off_count = 0;
                    // Start from the fast estimate when the slow one has not converged.
                    if (self.s2 - self.fast).abs() > 0.1 * self.fast.abs().max(10.0) {
                        self.s1 = self.fast;
                        self.s2 = self.fast;
                    }
                }
            } else {
                self.on_count = 0;
            }
        }

        if self.signal {
            // 2·s1 − s2 cancels the cascade's lag on ramps (accel/decel, scratches).
            self.speed = (2.0 * self.s1 - self.s2) / self.nominal_hz;
            self.last_good_speed = self.speed;
        } else {
            self.speed = 0.0;
        }
        if self.cfg.format.has_position_code() {
            // Align the phase axis with the envelope (see `update_envelope_delay`).
            let dir = ((self.s2 + self.fast) / (0.1 * self.nominal_hz)).clamp(-1.0, 1.0);
            self.position.process(self.unwrapped - dir * self.env_delay, rad, self.signal);
        }
        self.speed
    }

    /// Absolute-position decoding state.
    pub fn position_status(&self) -> PositionStatus {
        if self.cfg.format.has_position_code() {
            self.position.status()
        } else {
            PositionStatus::Unsupported
        }
    }

    /// Absolute record position in seconds at nominal speed (record time, including the
    /// lead-in), only while the position code is locked. Never a guess.
    pub fn position_secs(&self) -> Option<f64> {
        if !self.cfg.format.has_position_code() {
            return None;
        }
        self.position.record_cycles().map(|c| c / self.nominal_hz)
    }

    /// Confidence 0..1 of [`Self::position_secs`].
    pub fn position_confidence(&self) -> f32 {
        if self.cfg.format.has_position_code() {
            self.position.confidence()
        } else {
            0.0
        }
    }

    /// The position decoder (wiring, counters).
    pub fn position_decoder(&self) -> &PositionDecoder {
        &self.position
    }

    /// Direction-corrected speed: the decoded speed, negated when the position code showed
    /// that the wiring reverses the direction (swapped or singly inverted channels).
    pub fn corrected_speed(&self) -> f64 {
        match self.position.wiring() {
            Some(w) if self.cfg.format.has_position_code() && w.reversed() => -self.speed,
            _ => self.speed,
        }
    }

    /// Process an interleaved stereo block. Returns the speed at its end.
    pub fn process(&mut self, input: &[f32]) -> f64 {
        for f in input.as_chunks::<2>().0 {
            self.process_sample(f[0], f[1]);
        }
        self.speed
    }
}

/// Synthesises a quadrature timecode carrier (left leads right when forwards).
#[derive(Debug, Clone)]
pub struct TimecodeGenerator {
    sr: f64,
    nominal_hz: f64,
    phase: f64,
    /// Peak amplitude per channel.
    pub amplitude: f32,
    /// Scale the amplitude with |speed| like a velocity-sensitive cartridge
    /// (clamped to 0.05..2 × `amplitude`).
    pub amplitude_follows_speed: bool,
}

impl TimecodeGenerator {
    /// Create a generator for a nominal carrier frequency.
    pub fn new(nominal_hz: f64, sample_rate: u32) -> Self {
        Self {
            sr: sample_rate as f64,
            nominal_hz,
            phase: 0.0,
            amplitude: 0.5,
            amplitude_follows_speed: false,
        }
    }

    /// Generator matching a decoder configuration.
    pub fn for_config(cfg: &TimecodeConfig, sample_rate: u32) -> Self {
        Self::new(cfg.nominal_hz() as f64, sample_rate)
    }

    /// Next stereo sample at `speed` (signed ratio).
    #[inline]
    pub fn next(&mut self, speed: f64) -> (f32, f32) {
        let a = if self.amplitude_follows_speed {
            self.amplitude * (speed.abs() as f32).clamp(0.05, 2.0)
        } else {
            self.amplitude
        };
        let out = ((self.phase.cos() as f32) * a, (self.phase.sin() as f32) * a);
        self.phase = (self.phase + 2.0 * PI * self.nominal_hz * speed / self.sr).rem_euclid(2.0 * PI);
        out
    }

    /// Fill an interleaved stereo buffer at constant speed.
    pub fn render(&mut self, speed: f64, out: &mut [f32]) {
        for f in out.as_chunks_mut::<2>().0 {
            let (l, r) = self.next(speed);
            f[0] = l;
            f[1] = r;
        }
    }

    /// Generate `seconds` of interleaved stereo following `speed_at(t_seconds)`.
    /// Allocates; not for the audio thread.
    pub fn generate(&mut self, seconds: f64, speed_at: impl Fn(f64) -> f64) -> Vec<f32> {
        let frames = (seconds * self.sr) as usize;
        let mut out = Vec::with_capacity(frames * 2);
        for i in 0..frames {
            let (l, r) = self.next(speed_at(i as f64 / self.sr));
            out.push(l);
            out.push(r);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Deterministic Gaussian-ish noise (xorshift + sum of uniforms).
    struct Noise(u64);
    impl Noise {
        fn uniform(&mut self) -> f32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 40) as f32 / (1u64 << 24) as f32 - 0.5
        }
        /// Unit-variance approximately Gaussian sample.
        fn gauss(&mut self) -> f32 {
            (0..6).map(|_| self.uniform()).sum::<f32>() * std::f32::consts::SQRT_2
        }
    }

    fn cfg(format: TimecodeFormat) -> TimecodeConfig {
        TimecodeConfig { format, ..Default::default() }
    }

    /// Decode a buffer, returning per-sample speeds.
    fn decode(dec: &mut TimecodeDecoder, buf: &[f32]) -> Vec<f64> {
        buf.as_chunks::<2>().0.iter().map(|f| dec.process_sample(f[0], f[1])).collect()
    }

    fn mean(v: &[f64]) -> f64 {
        v.iter().sum::<f64>() / v.len() as f64
    }

    fn check_constant(format: TimecodeFormat, sr: u32, speed: f64, tol: f64) {
        let c = cfg(format);
        let mut g = TimecodeGenerator::for_config(&c, sr);
        let mut d = TimecodeDecoder::new(sr, c);
        let buf = g.generate(0.6, |_| speed);
        let s = decode(&mut d, &buf);
        assert!(d.signal(), "{format:?} {sr} {speed}: no signal");
        let tail = &s[(0.3 * sr as f64) as usize..];
        let m = mean(tail);
        assert!((m - speed).abs() <= tol * speed.abs(), "{format:?} {sr} Hz speed {speed}: mean {m}");
        let worst = tail.iter().map(|x| (x - speed).abs()).fold(0.0, f64::max);
        assert!(
            worst <= (2.0 * tol * speed.abs()).max(0.001),
            "{format:?} {sr} Hz speed {speed}: worst dev {worst}"
        );
    }

    #[test]
    fn constant_speeds_decode_within_one_percent() {
        for speed in [1.0, 0.5, 2.0, -1.0, 0.05, 4.0, -0.02] {
            check_constant(TimecodeFormat::SeratoCv02, 48_000, speed, 0.01);
        }
    }

    #[test]
    fn all_formats_and_sample_rates() {
        for sr in [44_100, 48_000, 96_000] {
            for f in TimecodeFormat::ALL {
                for speed in [1.0, -1.0, 0.1, 3.5] {
                    check_constant(f, sr, speed, 0.01);
                }
            }
        }
    }

    #[test]
    fn rpm_45_reference() {
        let c33 = cfg(TimecodeFormat::SeratoCv02);
        let c45 = TimecodeConfig { rpm: TimecodeRpm::Rpm45, ..c33 };
        // A 33 record played at 45 rpm reads 1.35× on a 33 reference, 1.0 on a 45 one.
        let mut g = TimecodeGenerator::for_config(&c33, 48_000);
        let buf = g.generate(0.4, |_| 1.35);
        let mut d = TimecodeDecoder::new(48_000, c45);
        let s = decode(&mut d, &buf);
        assert!((s.last().unwrap() - 1.0).abs() < 0.01, "{}", s.last().unwrap());
    }

    #[test]
    fn speed_ramp_is_tracked_with_small_lag() {
        let sr = 48_000;
        let c = cfg(TimecodeFormat::SeratoCv02);
        let mut g = TimecodeGenerator::for_config(&c, sr);
        let mut d = TimecodeDecoder::new(sr, c);
        let curve = |t: f64| if t < 0.2 { 0.5 } else { (0.5 + 1.5 * (t - 0.2)).min(2.0) };
        let buf = g.generate(1.5, curve);
        let s = decode(&mut d, &buf);
        for i in ((0.3 * sr as f64) as usize..s.len()).step_by(480) {
            let truth = curve(i as f64 / sr as f64);
            assert!(
                (s[i] - truth).abs() < 0.02 * truth,
                "t={} truth {truth} got {}",
                i as f64 / sr as f64,
                s[i]
            );
        }
    }

    #[test]
    fn direction_reversal_detected_on_time() {
        let sr = 48_000;
        let c = cfg(TimecodeFormat::SeratoCv02);
        let mut g = TimecodeGenerator::for_config(&c, sr);
        let mut d = TimecodeDecoder::new(sr, c);
        // Scratch: ±1.5× sine at 2 Hz → zero crossings every 250 ms.
        let curve = |t: f64| 1.5 * (2.0 * PI * 2.0 * t).sin();
        let buf = g.generate(1.6, curve);
        let s = decode(&mut d, &buf);
        for i in (11000..14000).step_by(100) {
            eprintln!("{} {:.4} {:.4}", i as f64 / sr as f64, curve(i as f64 / sr as f64), s[i]);
        }
        let skip = (0.1 * sr as f64) as usize;
        let mut crossings = Vec::new();
        for i in skip..s.len() {
            if (s[i] > 0.0) != (s[i - 1] > 0.0) && s[i] != 0.0 && s[i - 1] != 0.0 {
                crossings.push(i as f64 / sr as f64);
            }
        }
        // Signal must not drop out while turning around.
        assert!(s[skip..].iter().filter(|x| **x == 0.0).count() < 10);
        let expected = [0.25, 0.5, 0.75, 1.0, 1.25, 1.5];
        assert_eq!(crossings.len(), expected.len(), "{crossings:?}");
        for (c, e) in crossings.iter().zip(expected) {
            assert!((c - e).abs() < 0.008, "crossing at {c}, expected {e}");
        }
        // Mid-stroke speeds are right in both directions.
        let at = |t: f64| s[(t * sr as f64) as usize];
        assert!((at(0.625) - curve(0.625)).abs() < 0.05, "{}", at(0.625));
        assert!((at(0.375) - curve(0.375)).abs() < 0.05, "{}", at(0.375));
    }

    #[test]
    fn noisy_signal_with_hum_dc_and_imbalance() {
        for sr in [44_100, 48_000, 96_000] {
            let c = cfg(TimecodeFormat::SeratoCv02);
            let mut g = TimecodeGenerator::for_config(&c, sr);
            g.amplitude = 0.3;
            let mut buf = g.generate(0.8, |_| 1.0);
            // 20 dB SNR white noise (independent per channel), relative to carrier power.
            let carrier_rms = 0.3 / std::f32::consts::SQRT_2;
            let noise_rms = carrier_rms * 0.1;
            let mut n = Noise(0x1234_5678_9abc_def1);
            for (i, f) in buf.as_chunks_mut::<2>().0.iter_mut().enumerate() {
                let t = i as f32 / sr as f32;
                let hum = 0.03 * (2.0 * std::f32::consts::PI * 50.0 * t).sin()
                    + 0.01 * (2.0 * std::f32::consts::PI * 150.0 * t).sin();
                f[0] = f[0] + n.gauss() * noise_rms + hum + 0.1;
                f[1] = 0.4 * f[1] + n.gauss() * noise_rms * 0.4 + hum - 0.05;
            }
            let mut d = TimecodeDecoder::new(sr, c);
            let s = decode(&mut d, &buf);
            assert!(d.signal());
            let tail = &s[(0.3 * sr as f64) as usize..];
            let m = mean(tail);
            assert!((m - 1.0).abs() < 0.01, "{sr}: mean {m}");
            let worst = tail.iter().map(|x| (x - 1.0).abs()).fold(0.0, f64::max);
            assert!(worst < 0.05, "{sr}: worst {worst}");
        }
    }

    #[test]
    fn quiet_phono_level_decodes() {
        let c = cfg(TimecodeFormat::TraktorMk2);
        let mut g = TimecodeGenerator::for_config(&c, 48_000);
        g.amplitude = 0.005; // ≈ −49 dBFS RMS
        let buf = g.generate(0.5, |_| 1.0);
        let mut d = TimecodeDecoder::new(48_000, c);
        let s = decode(&mut d, &buf);
        assert!(d.signal(), "level {}", d.level_db());
        assert!((s.last().unwrap() - 1.0).abs() < 0.01);
    }

    #[test]
    fn silence_and_noise_give_no_signal() {
        let sr = 48_000;
        let c = cfg(TimecodeFormat::SeratoCv02);
        // Silence.
        let mut d = TimecodeDecoder::new(sr, c);
        let s = decode(&mut d, &vec![0.0; sr as usize]);
        assert!(!d.signal());
        assert!(s.iter().all(|x| *x == 0.0));
        // Loud independent noise.
        let mut n = Noise(42);
        let noise: Vec<f32> = (0..sr * 2).map(|_| n.gauss() * 0.2).collect();
        let mut d = TimecodeDecoder::new(sr, c);
        let s = decode(&mut d, &noise);
        assert!(s.iter().all(|x| *x == 0.0), "noise decoded as speed");
        // Mono (common-mode) noise and hum.
        let mut mono = Vec::with_capacity(sr as usize * 2);
        for i in 0..sr as usize {
            let v = n.gauss() * 0.05 + 0.2 * (2.0 * std::f32::consts::PI * 60.0 * i as f32 / sr as f32).sin();
            mono.push(v);
            mono.push(v);
        }
        let mut d = TimecodeDecoder::new(sr, c);
        let s = decode(&mut d, &mono);
        assert!(s.iter().all(|x| *x == 0.0), "hum decoded as speed");
        // Quiet noise floor.
        let floor: Vec<f32> = (0..sr * 2).map(|_| n.gauss() * 1e-4).collect();
        let mut d = TimecodeDecoder::new(sr, c);
        decode(&mut d, &floor);
        assert!(!d.signal());
    }

    #[test]
    fn needle_lift_drops_signal_quickly() {
        let sr = 48_000;
        let c = cfg(TimecodeFormat::SeratoCv02);
        let mut g = TimecodeGenerator::for_config(&c, sr);
        let mut buf = g.generate(0.5, |_| 1.0);
        buf.extend(std::iter::repeat_n(0.0, sr as usize / 5));
        let mut d = TimecodeDecoder::new(sr, c);
        let s = decode(&mut d, &buf);
        let lift = (0.5 * sr as f64) as usize;
        assert!((s[lift - 1] - 1.0).abs() < 0.01);
        let off = s[lift..].iter().position(|x| *x == 0.0).unwrap();
        assert!(off < sr as usize / 50, "took {} ms", off * 1000 / sr as usize);
        // No garbage before going silent.
        assert!(s[lift..lift + off].iter().all(|x| (x - 1.0).abs() < 0.1));
        assert!((d.last_good_speed() - 1.0).abs() < 0.1);
    }

    #[test]
    fn swapped_channels_invert_direction_and_option_fixes_it() {
        let sr = 48_000;
        let c = cfg(TimecodeFormat::SeratoCv02);
        let mut g = TimecodeGenerator::for_config(&c, sr);
        let mut buf = g.generate(0.4, |_| 1.0);
        for f in buf.as_chunks_mut::<2>().0 {
            f.swap(0, 1);
        }
        let mut d = TimecodeDecoder::new(sr, c);
        assert!((d.process(&buf) + 1.0).abs() < 0.01);
        let mut d = TimecodeDecoder::new(sr, TimecodeConfig { swap: true, ..c });
        assert!((d.process(&buf) - 1.0).abs() < 0.01);
        // Inverting one channel also flips direction; both options cancel out.
        let mut d = TimecodeDecoder::new(sr, TimecodeConfig { invert: true, ..c });
        assert!((d.process(&buf) - 1.0).abs() < 0.01);
        let mut d = TimecodeDecoder::new(sr, TimecodeConfig { swap: true, invert: true, ..c });
        assert!((d.process(&buf) + 1.0).abs() < 0.01);
    }

    #[test]
    fn velocity_sensitive_amplitude_and_format_ids() {
        let c = cfg(TimecodeFormat::MixVibes);
        let mut g = TimecodeGenerator::for_config(&c, 48_000);
        g.amplitude_follows_speed = true;
        let buf = g.generate(0.6, |_| 0.3);
        let mut d = TimecodeDecoder::new(48_000, c);
        assert!((d.process(&buf) - 0.3).abs() < 0.003);
        for f in TimecodeFormat::ALL {
            assert_eq!(TimecodeFormat::from_id(f.id()), f);
        }
        let custom = TimecodeConfig { format: TimecodeFormat::Custom, custom_hz: 3000.0, ..c };
        assert_eq!(custom.nominal_hz(), 3000.0);
    }
}
