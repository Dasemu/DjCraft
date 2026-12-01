//! Loudness measurement per ITU-R BS.1770-4 / EBU R128 and automatic gain.
//!
//! * integrated loudness in LUFS (K-weighting, 400 ms blocks with 75 % overlap,
//!   absolute gate at -70 LUFS and relative gate 10 LU below),
//! * loudness range in LU per EBU Tech 3342 (3 s windows, -20 LU relative gate,
//!   10th to 95th percentile),
//! * true peak in dBTP (4x oversampled).
//!
//! The K-weighting biquads are derived from the analog prototype parameters so they
//! are correct at any sample rate (at 48 kHz they reproduce the published values).

use std::f64::consts::PI;

/// Default target loudness in LUFS for auto gain.
pub const TARGET_LUFS: f32 = -14.0;
/// Maximum auto gain magnitude in dB.
pub const MAX_GAIN_DB: f32 = 12.0;
/// Maximum true peak (dBTP) allowed after applying the auto gain.
pub const MAX_TRUE_PEAK_DBTP: f32 = -1.0;

const ABS_GATE_LUFS: f64 = -70.0;
const LUFS_OFFSET: f64 = -0.691;

/// Result of a loudness measurement.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct LoudnessReport {
    /// Gated integrated loudness in LUFS (`None` for silence / too short input).
    pub integrated_lufs: Option<f32>,
    /// Loudness range in LU (`None` if there is not enough programme material).
    pub range_lu: Option<f32>,
    /// True peak in dBTP (`None` for digital silence).
    pub true_peak_dbtp: Option<f32>,
}

#[derive(Clone, Copy)]
struct Biquad {
    b: [f64; 3],
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
}

impl Biquad {
    fn process(&mut self, x: f64) -> f64 {
        let y = self.b[0] * x + self.z1;
        self.z1 = self.b[1] * x - self.a1 * y + self.z2;
        self.z2 = self.b[2] * x - self.a2 * y;
        y
    }
}

/// K-weighting filter chain (stage 1 high shelf, stage 2 RLB high-pass).
fn k_weighting(fs: f64) -> [Biquad; 2] {
    // Stage 1: high shelf, analog prototype parameters.
    let f0 = 1681.974450955533;
    let g = 3.999843853973347;
    let q = 0.7071752369554196;
    let k = (PI * f0 / fs).tan();
    let vh = 10f64.powf(g / 20.0);
    let vb = vh.powf(0.4996667741545416);
    let a0 = 1.0 + k / q + k * k;
    let shelf = Biquad {
        b: [(vh + vb * k / q + k * k) / a0, 2.0 * (k * k - vh) / a0, (vh - vb * k / q + k * k) / a0],
        a1: 2.0 * (k * k - 1.0) / a0,
        a2: (1.0 - k / q + k * k) / a0,
        z1: 0.0,
        z2: 0.0,
    };
    // Stage 2: RLB high-pass.
    let f0 = 38.13547087602444;
    let q = 0.5003270373238773;
    let k = (PI * f0 / fs).tan();
    let a0 = 1.0 + k / q + k * k;
    let hp = Biquad {
        b: [1.0, -2.0, 1.0],
        a1: 2.0 * (k * k - 1.0) / a0,
        a2: (1.0 - k / q + k * k) / a0,
        z1: 0.0,
        z2: 0.0,
    };
    [shelf, hp]
}

fn lufs(energy: f64) -> f64 {
    LUFS_OFFSET + 10.0 * energy.log10()
}

/// Mean K-weighted energy (summed over channels) of every 100 ms sub-block.
fn sub_block_energies(stereo: &[f32], sample_rate: u32) -> Vec<f64> {
    let step = ((sample_rate as f64 * 0.1).round() as usize).max(1);
    let mut fl = k_weighting(sample_rate as f64);
    let mut fr = fl;
    let mut out = Vec::with_capacity(stereo.len() / 2 / step + 1);
    for chunk in stereo.chunks_exact(2 * step) {
        let mut acc = 0.0f64;
        for f in chunk.as_chunks::<2>().0.iter() {
            let l = fr_l(&mut fl, f[0]);
            let r = fr_l(&mut fr, f[1]);
            acc += l * l + r * r;
        }
        out.push(acc / step as f64);
    }
    out
}

fn fr_l(f: &mut [Biquad; 2], x: f32) -> f64 {
    let y = f[0].process(x as f64);
    f[1].process(y)
}

/// Gated mean energy per BS.1770 given window energies and a relative gate in LU.
fn gated_mean(energies: &[f64], rel_gate_lu: f64) -> Option<f64> {
    let (sum, n) = energies
        .iter()
        .filter(|&&e| e > 0.0 && lufs(e) > ABS_GATE_LUFS)
        .fold((0.0, 0usize), |(s, n), &e| (s + e, n + 1));
    if n == 0 {
        return None;
    }
    let thr = lufs(sum / n as f64) + rel_gate_lu;
    let (sum, n) = energies
        .iter()
        .filter(|&&e| e > 0.0 && lufs(e) > ABS_GATE_LUFS && lufs(e) > thr)
        .fold((0.0, 0usize), |(s, n), &e| (s + e, n + 1));
    (n > 0).then(|| sum / n as f64)
}

/// Sliding sums of `n` consecutive sub-blocks (mean energy).
fn windows(sub: &[f64], n: usize) -> Vec<f64> {
    if sub.len() < n {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(sub.len() - n + 1);
    let mut acc: f64 = sub[..n].iter().sum();
    out.push(acc / n as f64);
    for i in n..sub.len() {
        acc += sub[i] - sub[i - n];
        // Guard against negative drift from cancellation.
        out.push(acc.max(0.0) / n as f64);
    }
    out
}

/// Integrated loudness in LUFS of interleaved stereo audio.
pub fn integrated_lufs(stereo: &[f32], sample_rate: u32) -> Option<f32> {
    integrated_from_sub(&sub_block_energies(stereo, sample_rate))
}

fn integrated_from_sub(sub: &[f64]) -> Option<f32> {
    gated_mean(&windows(sub, 4), -10.0).map(|e| lufs(e) as f32)
}

fn range_from_sub(sub: &[f64]) -> Option<f32> {
    let wins = windows(sub, 30);
    let abs: Vec<f64> = wins.iter().copied().filter(|&e| e > 0.0 && lufs(e) > ABS_GATE_LUFS).collect();
    if abs.is_empty() {
        return None;
    }
    let abs_mean = abs.iter().sum::<f64>() / abs.len() as f64;
    let thr = lufs(abs_mean) - 20.0;
    let mut l: Vec<f64> = abs.iter().map(|&e| lufs(e)).filter(|&l| l > thr).collect();
    if l.len() < 2 {
        return None;
    }
    l.sort_by(|a, b| a.total_cmp(b));
    let pct = |p: f64| {
        let pos = p * (l.len() - 1) as f64;
        let lo = pos.floor() as usize;
        let hi = (lo + 1).min(l.len() - 1);
        l[lo] + (l[hi] - l[lo]) * (pos - lo as f64)
    };
    Some((pct(0.95) - pct(0.10)) as f32)
}

const TP_TAPS: usize = 12; // taps per phase
const TP_PHASES: usize = 3; // interpolated phases (1/4, 2/4, 3/4)

fn tp_kernel() -> ([[f32; TP_TAPS]; TP_PHASES], f32) {
    let mut h = [[0.0f32; TP_TAPS]; TP_PHASES];
    let mut bound = 0.0f32;
    for (p, taps) in h.iter_mut().enumerate() {
        let frac = (p + 1) as f64 / 4.0;
        let mut sum_abs = 0.0f32;
        for (j, t) in taps.iter_mut().enumerate() {
            // Tap j multiplies sample x[n - TP_TAPS/2 + 1 + j]; output lies at n + frac.
            let d = (j as f64 - (TP_TAPS / 2 - 1) as f64) - frac;
            let sinc = if d.abs() < 1e-12 { 1.0 } else { (PI * d).sin() / (PI * d) };
            let w = 0.5 * (1.0 + (PI * d / (TP_TAPS as f64 / 2.0)).cos()); // Hann
            *t = (sinc * w) as f32;
            sum_abs += t.abs();
        }
        bound = bound.max(sum_abs);
    }
    (h, bound)
}

/// Linear true peak (4x oversampled) of one interleaved channel.
fn channel_true_peak(stereo: &[f32], ch: usize, kernel: &[[f32; TP_TAPS]; TP_PHASES], bound: f32) -> f32 {
    let x: Vec<f32> = stereo.iter().skip(ch).step_by(2).copied().collect();
    let mut peak = x.iter().fold(0.0f32, |m, v| m.max(v.abs()));
    if x.len() < TP_TAPS {
        return peak;
    }
    // Output between x[n] and x[n+1] uses x[n-5..=n+6].
    for w in x.windows(TP_TAPS) {
        let local = w.iter().fold(0.0f32, |m, v| m.max(v.abs()));
        if local * bound <= peak {
            continue;
        }
        for taps in kernel {
            let y: f32 = taps.iter().zip(w).map(|(a, b)| a * b).sum();
            peak = peak.max(y.abs());
        }
    }
    peak
}

/// True peak in dBTP of interleaved stereo audio (`None` for digital silence).
pub fn true_peak_dbtp(stereo: &[f32]) -> Option<f32> {
    let (k, bound) = tp_kernel();
    let (l, r) =
        rayon::join(|| channel_true_peak(stereo, 0, &k, bound), || channel_true_peak(stereo, 1, &k, bound));
    let p = l.max(r);
    (p > 1e-9).then(|| 20.0 * p.log10())
}

/// Measure integrated loudness, loudness range and true peak of interleaved stereo audio.
pub fn analyze(stereo: &[f32], sample_rate: u32) -> LoudnessReport {
    let (sub, tp) = rayon::join(|| sub_block_energies(stereo, sample_rate), || true_peak_dbtp(stereo));
    LoudnessReport {
        integrated_lufs: integrated_from_sub(&sub),
        range_lu: range_from_sub(&sub),
        true_peak_dbtp: tp,
    }
}

/// Gain in dB to bring a measured track to [`TARGET_LUFS`], clamped to ±12 dB and
/// limited so the true peak after gain stays at or below -1 dBTP.
///
/// Returns `None` when there is no measurable loudness (silence).
pub fn auto_gain_from_report(r: &LoudnessReport) -> Option<f32> {
    let l = r.integrated_lufs?;
    let mut g = ((TARGET_LUFS - l).clamp(-MAX_GAIN_DB, MAX_GAIN_DB) * 10.0).round() / 10.0;
    if let Some(tp) = r.true_peak_dbtp {
        while tp + g > MAX_TRUE_PEAK_DBTP + 1e-4 {
            g = (((MAX_TRUE_PEAK_DBTP - tp) * 10.0).floor() / 10.0).min(g - 0.1);
        }
    }
    Some(g)
}

/// Convenience: measure and compute the auto gain (0 dB for silence).
pub fn auto_gain_db(stereo: &[f32], sample_rate: u32) -> f32 {
    auto_gain_from_report(&analyze(stereo, sample_rate)).unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(sr: u32, secs: f32, freq: f32, amp_l: f32, amp_r: f32) -> Vec<f32> {
        let n = (sr as f32 * secs) as usize;
        let mut v = Vec::with_capacity(n * 2);
        for i in 0..n {
            let s = (2.0 * std::f64::consts::PI * freq as f64 * i as f64 / sr as f64).sin() as f32;
            v.push(s * amp_l);
            v.push(s * amp_r);
        }
        v
    }

    fn db(x: f32) -> f32 {
        10f32.powf(x / 20.0)
    }

    fn lufs_of(v: &[f32], sr: u32) -> f32 {
        integrated_lufs(v, sr).expect("measurable")
    }

    #[test]
    fn mono_channel_full_scale_997hz() {
        // BS.1770 conformance: 0 dBFS 997 Hz in one channel only = -3.01 LUFS
        // (mean square 0.5 -> -3.01 dB, K-weighting is +0.691 dB at 997 Hz which the
        // -0.691 offset cancels). Both channels carry +3.01 dB more: 0.0 LUFS.
        let one = lufs_of(&sine(48_000, 10.0, 997.0, 1.0, 0.0), 48_000);
        assert!((one + 3.01).abs() < 0.1, "{one}");
        let both = lufs_of(&sine(48_000, 10.0, 997.0, 1.0, 1.0), 48_000);
        assert!((both - 0.0).abs() < 0.1, "{both}");
        // Both channels at -23.0 dBFS peak read -23.0 LUFS.
        let ebu = lufs_of(&sine(48_000, 10.0, 997.0, db(-23.0), db(-23.0)), 48_000);
        assert!((ebu + 23.0).abs() < 0.1, "{ebu}");
    }

    #[test]
    fn scaling_shifts_loudness_exactly() {
        let a = lufs_of(&sine(48_000, 10.0, 997.0, 0.5, 0.5), 48_000);
        let b = lufs_of(&sine(48_000, 10.0, 997.0, 0.05, 0.05), 48_000);
        assert!(((a - b) - 20.0).abs() < 0.01, "{a} {b}");
    }

    #[test]
    fn sample_rate_independent() {
        let r: Vec<f32> = [44_100u32, 48_000, 96_000]
            .iter()
            .map(|&sr| lufs_of(&sine(sr, 10.0, 997.0, 0.3, 0.3), sr))
            .collect();
        assert!((r[0] - r[1]).abs() < 0.1 && (r[2] - r[1]).abs() < 0.1, "{r:?}");
    }

    #[test]
    fn k_weighting_matches_published_48k_coefficients() {
        let [shelf, hp] = k_weighting(48_000.0);
        assert!((shelf.b[0] - 1.53512485958697).abs() < 1e-9);
        assert!((shelf.b[1] + 2.69169618940638).abs() < 1e-9);
        assert!((shelf.b[2] - 1.19839281085285).abs() < 1e-9);
        assert!((shelf.a1 + 1.69065929318241).abs() < 1e-9);
        assert!((shelf.a2 - 0.73248077421585).abs() < 1e-9);
        assert!((hp.a1 + 1.99004745483398).abs() < 1e-9);
        assert!((hp.a2 - 0.99007225036621).abs() < 1e-9);
    }

    #[test]
    fn absolute_and_relative_gating() {
        let sr = 48_000;
        let mut loud = sine(sr, 10.0, 997.0, 0.3, 0.3);
        let alone = lufs_of(&loud, sr);
        loud.extend(std::iter::repeat_n(0.0, sr as usize * 2 * 50));
        let with_silence = lufs_of(&loud, sr);
        assert!((alone - with_silence).abs() < 0.2, "{alone} {with_silence}");

        // 10 s at L, 10 s at L-15. Quiet blocks are 15 LU below the loud mean, i.e.
        // below the relative gate (mean of all blocks is ~ L-3.0, gate at L-13), so
        // only the loud blocks survive: result == L (blocks straddling the boundary
        // are within -10 LU of the gate only when mostly loud; tolerance 0.2).
        let mut two = sine(sr, 10.0, 997.0, 0.3, 0.3);
        two.extend(sine(sr, 10.0, 997.0, 0.3 * db(-15.0), 0.3 * db(-15.0)));
        let g = lufs_of(&two, sr);
        assert!((g - alone).abs() < 0.2, "{g} vs {alone}");

        // Same with a quiet part only 6 LU lower: it is kept; energy mean of equal
        // lengths: 10log10((1 + 10^-0.6)/2) = -1.0 dB relative to the loud part.
        let mut near = sine(sr, 10.0, 997.0, 0.3, 0.3);
        near.extend(sine(sr, 10.0, 997.0, 0.3 * db(-6.0), 0.3 * db(-6.0)));
        let n = lufs_of(&near, sr);
        let expected = alone + 10.0 * ((1.0 + 10f32.powf(-0.6)) / 2.0).log10();
        assert!((n - expected).abs() < 0.2, "{n} vs {expected}");
    }

    #[test]
    fn silence_is_none() {
        let z = vec![0.0f32; 48_000 * 2 * 5];
        let r = analyze(&z, 48_000);
        assert_eq!(r, LoudnessReport::default());
        assert_eq!(auto_gain_from_report(&r), None);
        assert_eq!(auto_gain_db(&z, 48_000), 0.0);
    }

    #[test]
    fn loudness_range() {
        let sr = 48_000;
        let c = analyze(&sine(sr, 60.0, 997.0, 0.2, 0.2), sr);
        assert!(c.range_lu.unwrap() < 0.2, "{:?}", c.range_lu);
        let mut two = sine(sr, 60.0, 997.0, 0.2, 0.2);
        two.extend(sine(sr, 60.0, 997.0, 0.2 * db(-8.0), 0.2 * db(-8.0)));
        let r = analyze(&two, sr).range_lu.unwrap();
        assert!((r - 8.0).abs() < 0.5, "{r}");
    }

    #[test]
    fn true_peak_intersample() {
        // fs/4 sine at 45 degrees: samples are +-0.7071 but the waveform peaks at 1.0.
        let v: Vec<f32> = (0..4_000)
            .flat_map(|i| {
                let s = (std::f64::consts::FRAC_PI_2 * i as f64 + std::f64::consts::FRAC_PI_4).sin() as f32;
                [s, s]
            })
            .collect();
        let tp = true_peak_dbtp(&v).unwrap();
        let sample_peak = 20.0 * std::f32::consts::FRAC_1_SQRT_2.log10();
        assert!((tp - sample_peak - 3.01).abs() < 0.3, "{tp}");
    }

    #[test]
    fn gain_targets_and_limits() {
        let sr = 44_100;
        // Full-scale sine: loud (about -3 LUFS) -> attenuated towards -14 LUFS.
        let g = auto_gain_db(&sine(sr, 5.0, 997.0, 1.0, 1.0), sr);
        assert!((g + 12.0).abs() < 0.11, "gain {g}"); // wants -14 dB, clamped to -12
        let g = auto_gain_db(&sine(sr, 5.0, 997.0, db(-10.0), db(-10.0)), sr);
        assert!((g + 4.0).abs() < 0.2, "gain {g}"); // both channels at -10 dBFS = -10 LUFS
                                                    // Quiet track is boosted.
        let g = auto_gain_db(&sine(sr, 5.0, 997.0, 0.05, 0.05), sr);
        assert!(g > 8.0, "gain {g}");
        // Peaky quiet-ish material must not be boosted into clipping: sparse loud
        // click on a quiet bed.
        let mut v = sine(sr, 20.0, 997.0, 0.02, 0.02);
        v[1000] = 0.9;
        let r = analyze(&v, sr);
        let g = auto_gain_from_report(&r).unwrap();
        assert!(r.true_peak_dbtp.unwrap() + g <= -1.0 + 1e-3, "{r:?} {g}");
    }

    #[test]
    fn sixty_seconds_smoke() {
        let v = sine(44_100, 60.0, 440.0, 0.4, 0.3);
        let r = analyze(&v, 44_100);
        assert!(r.integrated_lufs.is_some() && r.true_peak_dbtp.is_some());
    }
}
