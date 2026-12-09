//! Tempo (BPM) and beat-phase estimation.
//!
//! Pipeline:
//! 1. Log-compressed spectral-flux onset envelope (STFT 1024 / hop 512).
//! 2. Local-mean subtraction + half-wave rectification.
//! 3. Autocorrelation over the 60–200 BPM lag range, weighted by a log-normal tempo
//!    prior centred on 125 BPM and reinforced with harmonic (2×, ½×) support.
//! 4. Fine BPM refinement by maximising onset energy on a rigid beat grid.
//! 5. Beat phase = grid offset with the highest onset energy.
//!
//! Dance music almost always has a fixed tempo, so a single BPM + first-beat anchor
//! (a rigid beat grid) is what DJ software needs for sync, loops and quantise.

use crate::stft::Stft;

/// Minimum confidence for a BPM to be reported.
pub const MIN_CONFIDENCE: f32 = 0.08;
/// Lowest tempo considered.
pub const MIN_BPM: f32 = 60.0;
/// Highest tempo considered.
pub const MAX_BPM: f32 = 200.0;

/// STFT size of the onset envelope.
pub(crate) const FFT_SIZE: usize = 1024;
/// Hop of the onset envelope (one envelope frame per `HOP` samples).
pub(crate) const HOP: usize = 512;

/// Result of tempo detection.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BpmResult {
    /// Estimated tempo in BPM.
    pub bpm: f32,
    /// Confidence in `0.0..=1.0` (higher = clearer periodicity).
    pub confidence: f32,
    /// Offset of the first beat in seconds.
    pub first_beat_secs: f64,
}

impl Default for BpmResult {
    fn default() -> Self {
        Self { bpm: 0.0, confidence: 0.0, first_beat_secs: 0.0 }
    }
}

/// Compute the onset-strength envelope at `sample_rate / HOP` frames per second.
pub fn onset_envelope(mono: &[f32], sample_rate: u32) -> (Vec<f32>, f32) {
    let fps = sample_rate as f32 / HOP as f32;
    if mono.len() < FFT_SIZE * 2 {
        return (Vec::new(), fps);
    }
    let mut stft = Stft::new(FFT_SIZE);
    let bins = stft.bins();
    // Only look up to ~11 kHz: hi-hats live there, everything above is noise.
    let max_bin = ((11_000.0 / sample_rate as f32) * FFT_SIZE as f32) as usize;
    let max_bin = max_bin.min(bins);
    let mut prev = vec![0.0f32; bins];
    let mut cur = vec![0.0f32; bins];
    let n_frames = (mono.len() - FFT_SIZE) / HOP + 1;
    let mut env = Vec::with_capacity(n_frames);
    for f in 0..n_frames {
        let start = f * HOP;
        stft.magnitudes(&mono[start..start + FFT_SIZE], &mut cur);
        let mut flux = 0.0f32;
        for k in 1..max_bin {
            let a = (1.0 + 100.0 * cur[k]).ln();
            let b = (1.0 + 100.0 * prev[k]).ln();
            let d = a - b;
            if d > 0.0 {
                flux += d;
            }
        }
        env.push(flux);
        std::mem::swap(&mut prev, &mut cur);
    }
    // Local mean subtraction (~0.5 s window) and rectification.
    let win = (fps * 0.5) as usize | 1;
    let half = win / 2;
    let mut out = vec![0.0f32; env.len()];
    let mut prefix = vec![0.0f64; env.len() + 1];
    for (i, v) in env.iter().enumerate() {
        prefix[i + 1] = prefix[i] + *v as f64;
    }
    for i in 0..env.len() {
        let lo = i.saturating_sub(half);
        let hi = (i + half + 1).min(env.len());
        let mean = ((prefix[hi] - prefix[lo]) / (hi - lo) as f64) as f32;
        out[i] = (env[i] - mean).max(0.0);
    }
    // Normalise.
    let max = out.iter().cloned().fold(0.0f32, f32::max);
    if max > 0.0 {
        out.iter_mut().for_each(|v| *v /= max);
    }
    (out, fps)
}

/// Detect tempo and beat phase of a mono signal.
pub fn detect(mono: &[f32], sample_rate: u32) -> BpmResult {
    let (env, fps) = onset_envelope(mono, sample_rate);
    detect_from_envelope(&env, fps, sample_rate)
}

/// [`detect`] on an onset envelope from [`onset_envelope`] (so callers that need the envelope
/// for more analysis compute it once).
pub fn detect_from_envelope(env: &[f32], fps: f32, sample_rate: u32) -> BpmResult {
    if env.len() < (fps * 4.0) as usize {
        return BpmResult::default();
    }

    // --- Autocorrelation over the tempo range -------------------------------
    let min_lag = (fps * 60.0 / MAX_BPM).floor() as usize;
    let max_lag = (fps * 60.0 / MIN_BPM).ceil() as usize;
    let max_lag = max_lag.min(env.len() / 2);
    if min_lag >= max_lag {
        return BpmResult::default();
    }
    // We need acf up to 2*max_lag for harmonic support.
    let acf_len = (2 * max_lag + 1).min(env.len() - 1);
    let mut acf = vec![0.0f32; acf_len + 1];
    let energy: f32 = env.iter().map(|v| v * v).sum::<f32>().max(1e-9);
    for lag in 1..=acf_len {
        let mut s = 0.0f32;
        let n = env.len() - lag;
        for i in 0..n {
            s += env[i] * env[i + lag];
        }
        acf[lag] = s / energy;
    }

    // Tempo prior: log-normal around 128 BPM, sigma 0.5 octave. This is what
    // resolves the octave ambiguity (87 vs 174 BPM) the DJ-conventional way:
    // drum & bass is 174, dubstep is 140, house is 128.
    let prior = |bpm: f32| -> f32 {
        let x = (bpm / 128.0).log2() / 0.5;
        (-0.5 * x * x).exp()
    };

    let mut best_lag = min_lag;
    let mut best_score = f32::NEG_INFINITY;
    for lag in min_lag..=max_lag {
        let bpm = 60.0 * fps / lag as f32;
        // Harmonic support from the 2-beat lag only. Adding the half-lag would
        // reward the double-tempo candidate for every real beat.
        let mut score = acf[lag];
        if 2 * lag <= acf_len {
            score += 0.5 * acf[2 * lag];
        }
        score *= prior(bpm);
        if score > best_score {
            best_score = score;
            best_lag = lag;
        }
    }

    // Parabolic refinement of the acf peak.
    let refined_lag = if best_lag > 1 && best_lag + 1 < acf.len() {
        let (a, b, c) = (acf[best_lag - 1], acf[best_lag], acf[best_lag + 1]);
        let denom = a - 2.0 * b + c;
        if denom.abs() > 1e-9 {
            best_lag as f32 + 0.5 * (a - c) / denom
        } else {
            best_lag as f32
        }
    } else {
        best_lag as f32
    };
    let coarse_bpm = 60.0 * fps / refined_lag;

    // Confidence: how much the chosen peak stands out against the acf mean.
    let mean_acf: f32 = acf[min_lag..=max_lag].iter().sum::<f32>() / (max_lag - min_lag + 1) as f32;
    let confidence = ((acf[best_lag] - mean_acf) / (acf[best_lag].abs() + 1e-6)).clamp(0.0, 1.0);

    // --- Fine refinement on a rigid grid --------------------------------------
    let (bpm, phase_frames) = refine_grid(env, fps, coarse_bpm);

    // Fold to the DJ-friendly 70..=180 range.
    let mut bpm = bpm;
    while bpm < 70.0 {
        bpm *= 2.0;
    }
    while bpm > 180.0 {
        bpm *= 0.5;
    }

    // First beat: phase (in envelope frames) -> seconds. Compensate the STFT
    // window centre (FFT_SIZE/2) since the onset is detected at the frame start.
    let beat_secs = 60.0 / bpm as f64;
    let mut first = phase_frames as f64 / fps as f64 + (FFT_SIZE as f64 / 2.0) / sample_rate as f64;
    while first >= beat_secs {
        first -= beat_secs;
    }
    while first < 0.0 {
        first += beat_secs;
    }

    BpmResult { bpm: (bpm * 100.0).round() / 100.0, confidence, first_beat_secs: first }
}

/// Search ±3 % around `coarse_bpm` for the BPM/phase maximising grid onset energy.
fn refine_grid(env: &[f32], fps: f32, coarse_bpm: f32) -> (f32, f32) {
    let mut best = (coarse_bpm, 0.0f32);
    let mut best_energy = f32::NEG_INFINITY;
    let steps = 61;
    for s in 0..steps {
        let factor = 0.97 + 0.06 * s as f32 / (steps - 1) as f32;
        let bpm = coarse_bpm * factor;
        let period = 60.0 * fps / bpm;
        let phase_steps = (period as usize).clamp(8, 256);
        for p in 0..phase_steps {
            let phase = period * p as f32 / phase_steps as f32;
            let e = grid_energy(env, period, phase);
            if e > best_energy {
                best_energy = e;
                best = (bpm, phase);
            }
        }
    }
    // Second pass with finer BPM resolution around the winner.
    let (b0, _) = best;
    let mut fine_best = best;
    for s in 0..41 {
        let bpm = b0 * (0.999 + 0.002 * s as f32 / 40.0);
        let period = 60.0 * fps / bpm;
        let phase_steps = (period as usize).clamp(8, 512);
        for p in 0..phase_steps {
            let phase = period * p as f32 / phase_steps as f32;
            let e = grid_energy(env, period, phase);
            if e > best_energy {
                best_energy = e;
                fine_best = (bpm, phase);
            }
        }
    }
    fine_best
}

/// Sum of (linearly interpolated) onset energy at every beat of a rigid grid.
#[inline]
fn grid_energy(env: &[f32], period: f32, phase: f32) -> f32 {
    let mut e = 0.0f32;
    let mut t = phase;
    let n = env.len();
    while (t as usize) + 1 < n {
        let i = t as usize;
        let frac = t - i as f32;
        e += env[i] * (1.0 - frac) + env[i + 1] * frac;
        t += period;
    }
    // Normalise by beat count so faster tempos aren't favoured.
    let beats = ((n as f32 - phase) / period).max(1.0);
    e / beats
}

#[cfg(test)]
mod tests {
    use super::*;

    fn click_track(bpm: f32, sr: u32, secs: f32, offset_secs: f32) -> Vec<f32> {
        let n = (sr as f32 * secs) as usize;
        let period = sr as f32 * 60.0 / bpm;
        let mut v = vec![0.0f32; n];
        let mut t = offset_secs * sr as f32;
        // Deterministic noise floor.
        let mut seed = 12345u32;
        for s in v.iter_mut() {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            *s = ((seed >> 9) as f32 / (1u32 << 23) as f32 - 1.0) * 0.01;
        }
        while (t as usize) < n {
            let start = t as usize;
            for i in 0..600.min(n - start) {
                let env = 1.0 - i as f32 / 600.0;
                v[start + i] += env * (i as f32 * 0.3).sin() * 0.9;
            }
            t += period;
        }
        v
    }

    #[test]
    fn detects_128_bpm() {
        let r = detect(&click_track(128.0, 44_100, 30.0, 0.0), 44_100);
        assert!((r.bpm - 128.0).abs() < 0.3, "bpm {}", r.bpm);
        assert!(r.confidence > MIN_CONFIDENCE);
        assert!(
            r.first_beat_secs < 0.03 || (60.0 / 128.0 - r.first_beat_secs) < 0.03,
            "first {}",
            r.first_beat_secs
        );
    }

    #[test]
    fn detects_174_bpm_and_phase() {
        let r = detect(&click_track(174.0, 48_000, 30.0, 0.2), 48_000);
        assert!((r.bpm - 174.0).abs() < 0.4, "bpm {}", r.bpm);
        assert!((r.first_beat_secs - 0.2).abs() < 0.03, "first {}", r.first_beat_secs);
    }

    #[test]
    fn detects_90_bpm() {
        let r = detect(&click_track(90.0, 44_100, 30.0, 0.0), 44_100);
        assert!((r.bpm - 90.0).abs() < 0.3, "bpm {}", r.bpm);
    }

    #[test]
    fn silence_has_no_confidence() {
        let r = detect(&vec![0.0f32; 44_100 * 10], 44_100);
        assert!(r.confidence < MIN_CONFIDENCE);
    }
}
