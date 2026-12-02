//! Tempo over time: decide whether a track needs a variable beat grid, and build it.
//!
//! Studio dance music has one tempo, and [`crate::bpm`]'s rigid grid fits it tightly. Live
//! recordings, tracks with a tempo change and music played by a drummer drift; for those this
//! module returns a multi-anchor [`TempoMap`]. It is deliberately conservative: a variable map is
//! returned only when the tracked beats clearly leave the rigid grid *and* the variable grid lands
//! on clearly more onset energy than the rigid one. Everything else keeps the one-anchor grid.
//!
//! Pipeline (all on the onset envelope of [`crate::bpm::onset_envelope`]):
//! 1. **Local tempo**: autocorrelation of 8 s windows every second, restricted to 0.7–1.4× the
//!    global beat period (so it cannot jump an octave) with harmonic support, median-filtered.
//!    This is the windowed-autocorrelation tempogram idea (Grosche & Müller, "Extracting
//!    predominant local pulse information from music recordings", IEEE TASLP 2011).
//! 2. **Beats**: dynamic-programming beat tracking (Ellis, "Beat tracking by dynamic
//!    programming", JNMR 36(1), 2007): each envelope frame scores its onset strength plus the best
//!    previous beat, penalised by the squared log ratio of the gap to the *local* period.
//! 3. **Sub-frame timing**: each beat moves to the parabolic peak of the envelope near it; weak
//!    beats (the tracker guessing through a quiet passage) get no weight in the fit.
//! 4. **Fit**: beat time against beat number as a continuous piecewise-linear function (a linear
//!    spline, solved by weighted least squares). Knots start at the two ends; the beat with the
//!    largest error gets a knot while it is outside the tolerance, then knots that are not needed
//!    are pruned again. Each knot becomes a tempo anchor.

use crate::bpm::{self, BpmResult, FFT_SIZE};
use crate::tempo_map::TempoMap;

/// How to build a grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GridMode {
    /// Variable only when the evidence is clear (the analysis default).
    Auto,
    /// Always one anchor.
    Steady,
    /// Variable whenever the tracked beats can be followed with confidence, even if the rigid
    /// grid fits almost as well ("re-analyse as variable").
    Variable,
}

/// Shortest track the variable analysis looks at (seconds).
const MIN_TRACK_SECS: f32 = 20.0;
/// Local tempo window and hop (seconds).
const WINDOW_SECS: f32 = 8.0;
const HOP_SECS: f32 = 1.0;
/// Penalty weight of the beat tracker's tempo deviation (Ellis's "tightness").
const TIGHTNESS: f32 = 120.0;
/// Smallest tolerance between a tracked beat and the grid (seconds).
const MIN_TOLERANCE: f64 = 0.012;
/// Fewest beats between two anchors.
const MIN_SEGMENT_BEATS: usize = 8;
/// At most one anchor per this many seconds on average (hard cap on detail).
const SECS_PER_ANCHOR_CAP: f64 = 2.0;
/// Auto mode: somewhere (one window) the variable grid must land on this much more onset energy
/// than the rigid one, and nowhere on less than `ENERGY_LOSS` of it.
const ENERGY_GAIN: f32 = 1.25;
const ENERGY_LOSS: f32 = 0.85;
/// Mean onset strength at the tracked beats, relative to the same peak picking anywhere in the
/// envelope, below which the beats are not trusted (noise scores about 2.5, drums about 6).
const MIN_BEAT_SALIENCE: f32 = 3.5;

/// One tracked beat.
#[derive(Debug, Clone, Copy)]
struct Beat {
    /// Time in seconds.
    secs: f64,
    /// Whether the beat is strong enough to fit.
    weight: f64,
}

/// Build the beat grid of a mono signal: one anchor from `global` (the rigid grid of
/// [`bpm::detect_from_envelope`]) unless `mode` and the evidence call for a variable one.
/// Returns `None` only when there is no tempo at all.
pub fn grid(env: &[f32], fps: f32, sample_rate: u32, global: &BpmResult, mode: GridMode) -> Option<TempoMap> {
    let rigid = TempoMap::constant(global.bpm as f64, global.first_beat_secs);
    if mode == GridMode::Steady {
        return rigid;
    }
    let variable = variable_grid(env, fps, sample_rate, global, mode);
    match (variable, &rigid) {
        (Some(v), Some(r)) => {
            if mode == GridMode::Variable {
                return Some(v);
            }
            // Auto: only when the variable grid is clearly on more of the music somewhere and
            // not clearly worse anywhere.
            let ev = windowed_onset_energy(env, fps, sample_rate, &v);
            let er = windowed_onset_energy(env, fps, sample_rate, r);
            let better = ev.iter().zip(&er).any(|(a, b)| *a > *b * ENERGY_GAIN);
            let worse = ev.iter().zip(&er).any(|(a, b)| *a < *b * ENERGY_LOSS);
            let total = ev.iter().sum::<f32>() >= er.iter().sum::<f32>();
            if better && !worse && total {
                Some(v)
            } else {
                rigid
            }
        }
        (Some(v), None) => Some(v),
        (None, _) => rigid,
    }
}

/// Mean onset envelope value at the grid's beats, per [`WINDOW_SECS`] window of the track.
fn windowed_onset_energy(env: &[f32], fps: f32, sample_rate: u32, map: &TempoMap) -> Vec<f32> {
    let offset = FFT_SIZE as f64 / 2.0 / sample_rate as f64;
    let dur = env.len() as f64 / fps as f64;
    let windows = (dur / WINDOW_SECS as f64).ceil().max(1.0) as usize;
    let mut sum = vec![0.0f32; windows];
    let mut count = vec![0u32; windows];
    let mut beat = map.beat_at(0.0).ceil();
    let mut hint = 0;
    for _ in 0..200_000 {
        let t = map.secs_of_beat_hinted(beat, &mut hint);
        if t >= dur {
            break;
        }
        beat += 1.0;
        let f = (t - offset) * fps as f64;
        if f < 0.0 {
            continue;
        }
        // The strongest onset within about a frame of the beat: a grid a few milliseconds off
        // an onset still counts as on it (the envelope's peaks are one frame wide).
        let i = f.round() as usize;
        let peak = env
            .get(i.saturating_sub(1)..(i + 2).min(env.len()))
            .map(|s| s.iter().fold(0.0f32, |m, v| m.max(*v)));
        let w = ((t / WINDOW_SECS as f64) as usize).min(windows - 1);
        if let (Some(p), Some(s), Some(c)) = (peak, sum.get_mut(w), count.get_mut(w)) {
            *s += p;
            *c += 1;
        }
    }
    sum.iter().zip(&count).map(|(s, c)| if *c == 0 { 0.0 } else { s / *c as f32 }).collect()
}

/// The variable grid, or `None` when the beats cannot be tracked with confidence or one
/// anchor explains them.
fn variable_grid(
    env: &[f32],
    fps: f32,
    sample_rate: u32,
    global: &BpmResult,
    mode: GridMode,
) -> Option<TempoMap> {
    if global.bpm <= 0.0 || (env.len() as f32) < MIN_TRACK_SECS * fps {
        return None;
    }
    let p0 = 60.0 * fps / global.bpm;
    let periods = local_periods(env, fps, p0)?;
    let beats = track_beats(env, fps, sample_rate, &periods, p0)?;
    fit_map(&beats, mode)
}

/// Local beat period (envelope frames) at every envelope frame.
fn local_periods(env: &[f32], fps: f32, p0: f32) -> Option<Vec<f32>> {
    let win = (WINDOW_SECS * fps) as usize;
    let hop = ((HOP_SECS * fps) as usize).max(1);
    let lo = (0.7 * p0).floor().max(2.0) as usize;
    let hi = (1.4 * p0).ceil() as usize;
    if win < 4 * hi || env.len() < win {
        return None;
    }
    // One estimate per hop, centred in its window.
    let mut centres = Vec::new();
    let mut est = Vec::new();
    let mut start = 0usize;
    let mut acf = vec![0.0f32; 2 * hi + 2];
    while start + win <= env.len() {
        let w = env.get(start..start + win)?;
        let energy: f32 = w.iter().map(|v| v * v).sum::<f32>().max(1e-9);
        for (lag, slot) in acf.iter_mut().enumerate() {
            let mut s = 0.0f32;
            if lag > 0 && lag < win {
                for (a, b) in w.iter().zip(&w[lag..]) {
                    s += a * b;
                }
            }
            *slot = s / energy;
        }
        let score = |lag: usize| -> f32 {
            let a = acf.get(lag).copied().unwrap_or(0.0);
            let h = acf.get(2 * lag).copied().unwrap_or(0.0);
            // Mild preference for the global period (log-normal, sigma 0.3 octave).
            let x = (lag as f32 / p0).log2() / 0.3;
            (a + 0.5 * h) * (-0.5 * x * x).exp()
        };
        let mut best = lo;
        for lag in lo..=hi {
            if score(lag) > score(best) {
                best = lag;
            }
        }
        // Parabolic refinement.
        let (a, b, c) = (score(best.saturating_sub(1)), score(best), score(best + 1));
        let denom = a - 2.0 * b + c;
        let period = if best > lo && best < hi && denom.abs() > 1e-9 {
            best as f32 + (0.5 * (a - c) / denom).clamp(-0.5, 0.5)
        } else {
            best as f32
        };
        centres.push(start + win / 2);
        est.push(period);
        start += hop;
    }
    if est.is_empty() {
        return None;
    }
    // Median filter (5 estimates) against single-window outliers.
    let smooth: Vec<f32> = (0..est.len())
        .map(|i| {
            let mut v: Vec<f32> = est[i.saturating_sub(2)..(i + 3).min(est.len())].to_vec();
            v.sort_by(f32::total_cmp);
            v.get(v.len() / 2).copied().unwrap_or(p0)
        })
        .collect();
    // Linear interpolation to every frame (held at the ends).
    let mut out = Vec::with_capacity(env.len());
    let mut j = 0usize;
    for f in 0..env.len() {
        while j + 1 < centres.len() && centres[j + 1] <= f {
            j += 1;
        }
        let p = match (centres.get(j), centres.get(j + 1), smooth.get(j), smooth.get(j + 1)) {
            (Some(&c0), Some(&c1), Some(&p0v), Some(&p1v)) if f >= c0 => {
                let u = (f - c0) as f32 / (c1 - c0).max(1) as f32;
                p0v + (p1v - p0v) * u.min(1.0)
            }
            (_, _, Some(&p0v), _) => p0v,
            _ => p0,
        };
        out.push(p);
    }
    Some(out)
}

/// Dynamic-programming beat tracking against the local period. Returns beats with sub-frame
/// timing in seconds, or `None` when the beats are not salient enough to trust.
fn track_beats(env: &[f32], fps: f32, sample_rate: u32, periods: &[f32], p0: f32) -> Option<Vec<Beat>> {
    let n = env.len();
    let mean = env.iter().sum::<f32>() / n.max(1) as f32;
    let var = env.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() / n.max(1) as f32;
    let sd = var.sqrt();
    if sd <= 1e-9 {
        return None;
    }
    let o: Vec<f32> = env.iter().map(|v| v / sd).collect();
    let mut score = vec![0.0f32; n];
    let mut back: Vec<Option<usize>> = vec![None; n];
    for t in 0..n {
        let p = periods.get(t).copied().unwrap_or(p0).max(2.0);
        let lo = (0.6 * p).round().max(1.0) as usize;
        let hi = (1.6 * p).round() as usize;
        let mut best = f32::NEG_INFINITY;
        let mut arg = None;
        for tau in lo..=hi {
            let Some(prev) = t.checked_sub(tau) else {
                break;
            };
            let r = (tau as f32 / p).ln();
            let s = score.get(prev).copied().unwrap_or(0.0) - TIGHTNESS * r * r;
            if s > best {
                best = s;
                arg = Some(prev);
            }
        }
        let own = o.get(t).copied().unwrap_or(0.0);
        if let (Some(a), true) = (arg, best > 0.0) {
            score[t] = own + best;
            back[t] = Some(a);
        } else {
            score[t] = own;
        }
    }
    // Last beat: the best score within the last period.
    let tail = (p0 * 1.5) as usize;
    let mut last = n.checked_sub(1)?;
    let mut best = f32::NEG_INFINITY;
    for (t, s) in score.iter().enumerate().skip(n.saturating_sub(tail)) {
        if *s > best {
            best = *s;
            last = t;
        }
    }
    let mut frames = vec![last];
    let mut cur = last;
    while let Some(prev) = back.get(cur).copied().flatten() {
        frames.push(prev);
        cur = prev;
        if frames.len() > n {
            return None;
        }
    }
    frames.reverse();
    if frames.len() < 4 * MIN_SEGMENT_BEATS {
        return None;
    }
    // Sub-frame peak near each beat, and its strength.
    let offset = FFT_SIZE as f64 / 2.0 / sample_rate as f64;
    let mut beats = Vec::with_capacity(frames.len());
    let mut strengths = Vec::with_capacity(frames.len());
    for &f in &frames {
        let lo = f.saturating_sub(2);
        let hi = (f + 2).min(n - 1);
        let mut pk = f;
        for i in lo..=hi {
            if o.get(i) > o.get(pk) {
                pk = i;
            }
        }
        let y = |i: usize| o.get(i).copied().unwrap_or(0.0);
        let frac = if pk > 0 && pk + 1 < n {
            let (a, b, c) = (y(pk - 1), y(pk), y(pk + 1));
            let d = a - 2.0 * b + c;
            if d.abs() > 1e-9 {
                (0.5 * (a - c) / d).clamp(-0.5, 0.5)
            } else {
                0.0
            }
        } else {
            0.0
        };
        let secs = (pk as f64 + frac as f64) / fps as f64 + offset;
        strengths.push(y(pk));
        beats.push(Beat { secs, weight: 1.0 });
    }
    // Salience: are the beats on onsets at all?
    // Baseline: the same peak picking anywhere (noise has peaks everywhere too).
    let o_mean = (0..n)
        .map(|i| o[i.saturating_sub(2)..(i + 3).min(n)].iter().fold(0.0f32, |m, v| m.max(*v)))
        .sum::<f32>()
        / n as f32;
    let b_mean = strengths.iter().sum::<f32>() / strengths.len() as f32;
    if o_mean <= 0.0 || b_mean < MIN_BEAT_SALIENCE * o_mean {
        return None;
    }
    // Weak beats (well below the typical beat) are guesses: do not fit them.
    let mut sorted = strengths.clone();
    sorted.sort_by(f32::total_cmp);
    let median = sorted.get(sorted.len() / 2).copied().unwrap_or(0.0);
    for (b, s) in beats.iter_mut().zip(&strengths) {
        if *s < 0.3 * median {
            b.weight = 0.0;
        }
    }
    Some(beats)
}

/// Weighted least-squares linear spline through `(k, t_k)` with knots at `knots` (beat indices,
/// increasing, first = 0, last = beats - 1). Returns the knot times.
fn fit_spline(beats: &[Beat], knots: &[usize]) -> Option<Vec<f64>> {
    let m = knots.len();
    if m < 2 {
        return None;
    }
    let mut diag = vec![1e-9f64; m];
    let mut off = vec![0.0f64; m]; // off[j] couples j and j+1
    let mut rhs = vec![0.0f64; m];
    for j in 0..m - 1 {
        let (k0, k1) = (*knots.get(j)?, *knots.get(j + 1)?);
        let len = (k1 - k0) as f64;
        // Each beat belongs to one interval: [k0, k1), and the last interval also takes k1.
        let end = if j + 2 == m { k1 } else { k1.saturating_sub(1) };
        for k in k0..=end {
            let b = beats.get(k)?;
            if b.weight <= 0.0 {
                continue;
            }
            let u = (k - k0) as f64 / len;
            let w = b.weight;
            diag[j] += w * (1.0 - u) * (1.0 - u);
            diag[j + 1] += w * u * u;
            off[j] += w * u * (1.0 - u);
            rhs[j] += w * (1.0 - u) * b.secs;
            rhs[j + 1] += w * u * b.secs;
        }
    }
    // Thomas algorithm (symmetric tridiagonal).
    let mut c = vec![0.0f64; m];
    let mut d = vec![0.0f64; m];
    for j in 0..m {
        let sub = if j > 0 { off[j - 1] } else { 0.0 };
        let denom = diag[j] - sub * if j > 0 { c[j - 1] } else { 0.0 };
        if denom.abs() < 1e-12 {
            return None;
        }
        c[j] = off[j] / denom;
        d[j] = (rhs[j] - sub * if j > 0 { d[j - 1] } else { 0.0 }) / denom;
    }
    let mut x = vec![0.0f64; m];
    for j in (0..m).rev() {
        x[j] = d[j] - if j + 1 < m { c[j] * x[j + 1] } else { 0.0 };
    }
    x.iter().all(|v| v.is_finite()).then_some(x)
}

/// Residual of every beat against the spline (0 for unweighted beats).
fn residuals(beats: &[Beat], knots: &[usize], x: &[f64]) -> Vec<f64> {
    let mut out = vec![0.0; beats.len()];
    for j in 0..knots.len().saturating_sub(1) {
        let (k0, k1) = (knots[j], knots[j + 1]);
        let (x0, x1) = (x[j], x[j + 1]);
        for k in k0..=k1.min(beats.len() - 1) {
            let u = (k - k0) as f64 / (k1 - k0).max(1) as f64;
            let b = beats[k];
            if b.weight > 0.0 {
                out[k] = b.secs - (x0 + (x1 - x0) * u);
            }
        }
    }
    out
}

/// Weighted beats in `lo..=hi`.
fn weighted_in(beats: &[Beat], lo: usize, hi: usize) -> usize {
    beats
        .get(lo..=hi.min(beats.len().saturating_sub(1)))
        .map_or(0, |s| s.iter().filter(|b| b.weight > 0.0).count())
}

/// Turn tracked beats into a tempo map: knots where the beats need them, `None` when one
/// anchor is enough.
fn fit_map(beats: &[Beat], mode: GridMode) -> Option<TempoMap> {
    let k = beats.len();
    if k < 4 * MIN_SEGMENT_BEATS {
        return None;
    }
    // Timing noise of the tracker: robust spread of the second differences (white noise of
    // variance s² gives second differences of variance 6 s²).
    let mut d2: Vec<f64> = (1..k - 1)
        .filter(|&i| beats[i - 1].weight > 0.0 && beats[i].weight > 0.0 && beats[i + 1].weight > 0.0)
        .map(|i| (beats[i + 1].secs - 2.0 * beats[i].secs + beats[i - 1].secs).abs())
        .collect();
    if d2.len() < MIN_SEGMENT_BEATS {
        return None;
    }
    d2.sort_by(f64::total_cmp);
    let mad = d2.get(d2.len() / 2).copied().unwrap_or(0.0);
    let sigma = 1.4826 * mad / 6f64.sqrt();
    let tol = (3.0 * sigma).max(MIN_TOLERANCE);

    let mut knots = vec![0usize, k - 1];
    let mut x = fit_spline(beats, &knots)?;
    let duration = beats[k - 1].secs - beats[0].secs;
    let cap = ((duration / SECS_PER_ANCHOR_CAP) as usize).max(2);
    // Steady unless the rigid fit misses by more than the tolerance (Variable mode lowers the
    // bar to the tracker's own noise).
    let worst = |r: &[f64]| r.iter().fold(0.0f64, |m, v| m.max(v.abs()));
    let steady_tol = if mode == GridMode::Variable { tol } else { tol * 1.5 };
    if worst(&residuals(beats, &knots, &x)) <= steady_tol {
        return None;
    }
    // Greedy refinement.
    while knots.len() < cap {
        let r = residuals(beats, &knots, &x);
        // Candidates by error, largest first, that leave both sides long and weighted enough.
        let mut order: Vec<usize> = (1..k - 1).filter(|i| r[*i].abs() > tol).collect();
        if order.is_empty() {
            break;
        }
        order.sort_by(|a, b| r[*b].abs().total_cmp(&r[*a].abs()));
        let pick = order.into_iter().find(|&i| {
            let j = knots.partition_point(|&q| q < i);
            let (Some(&left), Some(&right)) = (knots.get(j.wrapping_sub(1)), knots.get(j)) else {
                return false;
            };
            i - left >= MIN_SEGMENT_BEATS
                && right - i >= MIN_SEGMENT_BEATS
                && weighted_in(beats, left, i) >= MIN_SEGMENT_BEATS / 2
                && weighted_in(beats, i, right) >= MIN_SEGMENT_BEATS / 2
        });
        let Some(i) = pick else {
            break;
        };
        let at = knots.partition_point(|&q| q < i);
        knots.insert(at, i);
        x = fit_spline(beats, &knots)?;
    }
    // Prune knots the fit does not need (fewer anchors when in doubt).
    let mut j = 1;
    while j + 1 < knots.len() {
        let mut trial = knots.clone();
        trial.remove(j);
        match fit_spline(beats, &trial) {
            Some(tx) if worst(&residuals(beats, &trial, &tx)) <= tol => {
                knots = trial;
                x = tx;
            }
            _ => j += 1,
        }
    }
    if knots.len() <= 2 {
        return None;
    }
    // Anchors at the knots (the last knot only repeats the last segment's tempo).
    let pts: Vec<(f64, f64)> = knots.iter().zip(&x).map(|(&k, &t)| (t, k as f64)).collect();
    let n = pts.len();
    let (a, b) = (pts.get(n - 2)?, pts.get(n - 1)?);
    let last_bpm = 60.0 * (b.1 - a.1) / (b.0 - a.0);
    TempoMap::new(&pts[..n - 1], last_bpm)
}

/// [`grid`] from a mono signal (computes the onset envelope and the global tempo).
pub fn grid_from_mono(mono: &[f32], sample_rate: u32, mode: GridMode) -> Option<TempoMap> {
    let (env, fps) = bpm::onset_envelope(mono, sample_rate);
    let global = bpm::detect_from_envelope(&env, fps, sample_rate);
    if global.confidence < bpm::MIN_CONFIDENCE {
        return None;
    }
    grid(&env, fps, sample_rate, &global, mode)
}

#[cfg(test)]
mod tests;
