//! Downbeat and phrase estimation: which beat of the grid is beat 1 of a bar.
//!
//! The tempo grid ([`crate::bpm`], [`crate::tempo_track`]) says where the beats are; this module
//! decides which of them starts a bar. It looks at three kinds of evidence at every beat, each as
//! an accent relative to the track's average beat:
//!
//! * **Low-frequency onsets** (kick drum): a bar starts with a kick far more often than not
//!   (the idea of Hockman, Davies and Fujinaga, "One in the jungle: downbeat detection in
//!   hardcore, jungle and drum and bass", ISMIR 2012, who work on the kick/snare pattern per bar).
//! * **Harmonic change** at the beat: the distance between the spectrum of the beat just ended and
//!   the one starting (Davies and Plumbley, "A spectral difference approach to downbeat
//!   extraction in musical audio", EUSIPCO 2006; the "chord change possibility" that drives the
//!   strong-beat decision in Goto, "An audio-based real-time beat tracking system for music with
//!   or without drum-sounds", JNMR 30(2), 2001). Bass lines and chords change on bar lines.
//! * **Backbeat**: snare and clap energy sits on beats 2 and 4 (beats 2 and 3 of a waltz), which
//!   tells the bar lines from the beats between them when kicks are on every beat.
//!
//! For each hypothesis (which of the `n` beats of a bar is beat 1) the accents are summed; the
//! best hypothesis wins. Evidence is gathered over the whole track, so a breakdown without kick
//! or a pick-up before the first bar costs little. The metre is 4 beats unless a 3-beat bar
//! explains the accents clearly better (Klapuri, Eronen and Astola, "Analysis of the meter of
//! acoustic musical signals", IEEE TASLP 14(1), 2006, fold the same accent evidence over
//! candidate bar lengths). The **confidence** combines the margin over the runner-up with how
//! consistently the same hypothesis wins in separate stretches of the track; a metronome click
//! with no accents has no margin at all. Below [`MIN_CONFIDENCE`] the result stays
//! [`BarSource::Guessed`] (beat 1 is the first beat, four beats to the bar: today's behaviour).
//!
//! **Phrases**: with the bars known, the change between consecutive bars (spectrum, energy and
//! kick density) is folded over 8 and 16 bars (the periodicity evidence over several bars of
//! Klapuri et al.); a phrase length is reported only when the same phase carries a clear change
//! in most cycles.

use crate::bars::{BarInfo, BarSource};
use crate::stft::Stft;
use crate::tempo_map::TempoMap;

/// Confidence below which the bar position is reported as a guess.
pub const MIN_CONFIDENCE: f32 = 0.5;
/// Fewest beats the analysis needs (four bars).
const MIN_BEATS: usize = 16;
/// Most beats looked at.
const MAX_BEATS: usize = 6000;
/// Longest analysed audio's beats are capped so memory stays bounded.
const FLUX_FFT: usize = 1024;
const FLUX_HOP: usize = 128;
const SPEC_FFT: usize = 2048;
const SPEC_HOP: usize = 512;
/// Accent clipping (relative to the average beat).
const Z_MAX: f32 = 4.0;
/// Weights of the three kinds of evidence.
const W_LOW: f32 = 1.0;
const W_HARMONY: f32 = 1.0;
const W_BACKBEAT: f32 = 0.5;
/// A 3-beat bar must beat the 4-beat one by this factor of margin.
const METRE3_FACTOR: f32 = 1.8;
/// Bars on each side of a bar line when measuring phrase novelty.
const CONTEXT: usize = 4;
/// Beats per window of the consistency check.
const WINDOW_BEATS: usize = 32;

/// What the analysis found, with the numbers behind it (for tests and the CLI).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Estimate {
    /// The bar structure to store (guessed when the confidence is low).
    pub bars: BarInfo,
    /// Margin of the winning hypothesis over the runner-up (accent units).
    pub margin: f32,
    /// Fraction of track stretches that agree with the winner.
    pub consistency: f32,
    /// The best phase even when the result is only a guess (grid beat number mod bar length).
    pub best_offset: u8,
}

/// Estimate the bars of `mono` on `grid` (which keeps its tempo; only the bar fields differ in
/// the result). Returns the default (guessed) structure when there is too little to go on.
pub fn estimate(mono: &[f32], sample_rate: u32, grid: &TempoMap) -> BarInfo {
    estimate_detailed(mono, sample_rate, grid).bars
}

/// [`estimate`] with the evidence numbers.
pub fn estimate_detailed(mono: &[f32], sample_rate: u32, grid: &TempoMap) -> Estimate {
    let none = Estimate { bars: BarInfo::default(), margin: 0.0, consistency: 0.0, best_offset: 0 };
    let Some(f) = Features::new(mono, sample_rate, grid) else {
        return none;
    };
    let all = |k: usize| k < f.n;
    let s4 = f.scores(4, 0, f.n, all);
    let s3 = f.scores(3, 0, f.n, all);
    let (best4, margin4) = best_of(&s4);
    let (best3, margin3) = best_of(&s3);
    let (n, best, margin) = if margin3 > METRE3_FACTOR * margin4 && margin3 > 0.0 {
        (3usize, best3, margin3)
    } else {
        (4, best4, margin4)
    };
    // Consistency: the winner of each stretch of the track against the overall winner.
    let (mut agree, mut windows) = (0usize, 0usize);
    let mut start = 0;
    while start + WINDOW_BEATS <= f.n {
        let sc = f.scores(n, start, start + WINDOW_BEATS, |k| k < f.n);
        let (b, m) = best_of(&sc);
        // A stretch with no accents at all abstains.
        if m > 0.02 {
            windows += 1;
            agree += usize::from(b == best);
        }
        start += WINDOW_BEATS;
    }
    let consistency = if windows == 0 { 0.0 } else { agree as f32 / windows as f32 };
    let saturated = 1.0 - (-margin / 0.35).exp();
    let confidence = (saturated * consistency).clamp(0.0, 1.0);
    // Grid beat number of the first beat of the analysed range → offset in grid numbering.
    let offset = ((f.first_beat + best as i64).rem_euclid(n as i64)) as u8;
    let mut bars = BarInfo { beats_per_bar: n as u8, confidence, ..BarInfo::default() };
    if confidence >= MIN_CONFIDENCE {
        bars.offset = offset;
        bars.source = BarSource::Detected;
        if let Some((p, o)) = f.phrase(n, best) {
            bars.phrase_bars = p;
            // The phrase phase is in bars counted from bar 0 of the analysed range; convert to
            // bars counted from the grid's beat-number zero.
            let first_bar = (f.first_beat + best as i64 - i64::from(offset)).div_euclid(n as i64);
            bars.phrase_offset = (i64::from(o) + first_bar).rem_euclid(i64::from(p)) as u8;
        }
    } else {
        // Today's behaviour: beat 1 is the grid's first beat, four to the bar.
        bars.beats_per_bar = 4;
    }
    Estimate { bars: bars.sanitised(), margin, consistency, best_offset: offset }
}

/// Index of the largest score and its margin over the runner-up.
fn best_of(s: &[f32]) -> (usize, f32) {
    let mut best = 0;
    for (i, v) in s.iter().enumerate() {
        if *v > s.get(best).copied().unwrap_or(f32::MIN) {
            best = i;
        }
    }
    let top = s.get(best).copied().unwrap_or(0.0);
    let second = s.iter().enumerate().filter(|(i, _)| *i != best).map(|(_, v)| *v).fold(f32::MIN, f32::max);
    (best, if second == f32::MIN { 0.0 } else { top - second })
}

/// Beat-synchronous features of one signal on one grid.
struct Features {
    /// Beat number of the first analysed beat.
    first_beat: i64,
    /// Number of analysed beats.
    n: usize,
    /// Accents (relative to the mean beat, clipped): low onsets, harmonic change, mid onsets.
    low: Vec<f32>,
    harmony: Vec<f32>,
    mid: Vec<f32>,
    /// Beat-synchronous spectra (`bins` per beat) and the same for phrase analysis.
    spectra: Vec<f32>,
    bins: usize,
}

fn decimate(mono: &[f32], factor: usize) -> Vec<f32> {
    if factor <= 1 {
        return mono.to_vec();
    }
    mono.chunks_exact(factor).map(|c| c.iter().sum::<f32>() / factor as f32).collect()
}

fn accent(v: &[f32]) -> Vec<f32> {
    let mean = v.iter().sum::<f32>() / v.len().max(1) as f32;
    if mean <= 1e-9 {
        return vec![0.0; v.len()];
    }
    v.iter().map(|x| (x / mean - 1.0).clamp(-1.0, Z_MAX)).collect()
}

fn cosine_distance(a: &[f32], b: &[f32]) -> f32 {
    let (mut dot, mut na, mut nb) = (0.0f32, 0.0f32, 0.0f32);
    for (x, y) in a.iter().zip(b) {
        dot += x * y;
        na += x * x;
        nb += y * y;
    }
    if na <= 1e-12 || nb <= 1e-12 {
        return 0.0;
    }
    (1.0 - dot / (na.sqrt() * nb.sqrt())).clamp(0.0, 1.0)
}

impl Features {
    fn new(mono: &[f32], sample_rate: u32, grid: &TempoMap) -> Option<Features> {
        let factor = (sample_rate / 10_000).max(1) as usize;
        let sr = sample_rate as f32 / factor as f32;
        let x = decimate(mono, factor);
        if x.len() < SPEC_FFT * 2 || sr < 4000.0 {
            return None;
        }
        let dur = x.len() as f64 / f64::from(sr);
        let first = grid.beat_at(0.0).ceil() as i64;
        let last = grid.beat_at(dur).floor() as i64;
        let n = usize::try_from(last - first + 1).ok()?.min(MAX_BEATS);
        if n < MIN_BEATS {
            return None;
        }
        let times: Vec<f64> = (0..=n).map(|k| grid.secs_of_beat((first + k as i64) as f64)).collect();

        // --- onset flux in a low band and a mid band --------------------------------------
        let mut stft = Stft::new(FLUX_FFT);
        let bins = stft.bins();
        let df = sr / FLUX_FFT as f32;
        let band = |lo: f32, hi: f32| ((lo / df).ceil() as usize, ((hi / df) as usize).min(bins));
        let (l0, l1) = band(30.0, 160.0);
        let (m0, m1) = band(200.0, 4500.0);
        let frames = (x.len() - FLUX_FFT) / FLUX_HOP + 1;
        let (mut low_flux, mut mid_flux) = (vec![0.0f32; frames], vec![0.0f32; frames]);
        let mut prev = vec![0.0f32; bins];
        let mut cur = vec![0.0f32; bins];
        for f in 0..frames {
            let s = f * FLUX_HOP;
            stft.magnitudes(x.get(s..s + FLUX_FFT)?, &mut cur);
            let (mut lo, mut mi) = (0.0f32, 0.0f32);
            for k in l0..l1 {
                lo += ((1.0 + 100.0 * cur[k]).ln() - (1.0 + 100.0 * prev[k]).ln()).max(0.0);
            }
            for k in m0..m1 {
                mi += ((1.0 + 100.0 * cur[k]).ln() - (1.0 + 100.0 * prev[k]).ln()).max(0.0);
            }
            low_flux[f] = lo;
            mid_flux[f] = mi;
            std::mem::swap(&mut prev, &mut cur);
        }
        let flux_time = |f: usize| ((f * FLUX_HOP + FLUX_FFT / 2) as f64) / f64::from(sr);
        let peak_in = |flux: &[f32], a: f64, b: f64| -> f32 {
            let lo =
                (((a * f64::from(sr)) - (FLUX_FFT / 2) as f64) / FLUX_HOP as f64).ceil().max(0.0) as usize;
            let hi = ((((b * f64::from(sr)) - (FLUX_FFT / 2) as f64) / FLUX_HOP as f64).floor().max(0.0)
                as usize)
                .min(flux.len().saturating_sub(1));
            let mut m = 0.0f32;
            for f in lo..=hi {
                if flux_time(f) >= a && flux_time(f) <= b {
                    m = m.max(flux.get(f).copied().unwrap_or(0.0));
                }
            }
            m
        };
        let (mut low, mut mid) = (Vec::with_capacity(n), Vec::with_capacity(n));
        for k in 0..n {
            let t = times[k];
            low.push(peak_in(&low_flux, t - 0.045, t + 0.07));
            mid.push(peak_in(&mid_flux, t - 0.045, t + 0.07));
        }

        // --- beat-synchronous spectra for the harmonic change -----------------------------
        let mut spec = Stft::new(SPEC_FFT);
        let sbins = spec.bins();
        let sdf = sr / SPEC_FFT as f32;
        let (s0, s1) = (((40.0 / sdf).ceil() as usize).min(sbins), ((1500.0 / sdf) as usize).min(sbins));
        let width = s1.saturating_sub(s0);
        if width == 0 {
            return None;
        }
        let sframes = (x.len() - SPEC_FFT) / SPEC_HOP + 1;
        let mut frame_spec = vec![0.0f32; sframes * width];
        let mut mags = vec![0.0f32; sbins];
        for f in 0..sframes {
            let s = f * SPEC_HOP;
            spec.magnitudes(x.get(s..s + SPEC_FFT)?, &mut mags);
            for (j, k) in (s0..s1).enumerate() {
                frame_spec[f * width + j] = mags[k].sqrt();
            }
        }
        let sframe_time = |f: usize| ((f * SPEC_HOP + SPEC_FFT / 2) as f64) / f64::from(sr);
        let mut spectra = vec![0.0f32; n * width];
        for k in 0..n {
            let len = times[k + 1] - times[k];
            let (a, b) = (times[k] + 0.12 * len, times[k] + 0.95 * len);
            let f0 = ((a * f64::from(sr) - (SPEC_FFT / 2) as f64) / SPEC_HOP as f64).ceil().max(0.0) as usize;
            let f1 = (((b * f64::from(sr) - (SPEC_FFT / 2) as f64) / SPEC_HOP as f64).floor().max(0.0)
                as usize)
                .min(sframes.saturating_sub(1));
            let mut count = 0usize;
            let out = &mut spectra[k * width..(k + 1) * width];
            for f in f0..=f1.max(f0).min(sframes.saturating_sub(1)) {
                let t = sframe_time(f);
                if t < a - 0.5 * SPEC_HOP as f64 / f64::from(sr)
                    || t > b + 0.5 * SPEC_HOP as f64 / f64::from(sr)
                {
                    continue;
                }
                for (o, v) in out.iter_mut().zip(&frame_spec[f * width..(f + 1) * width]) {
                    *o += *v;
                }
                count += 1;
            }
            if count > 0 {
                out.iter_mut().for_each(|o| *o /= count as f32);
            }
        }
        let mut change = vec![0.0f32; n];
        for k in 1..n {
            change[k] =
                cosine_distance(&spectra[(k - 1) * width..k * width], &spectra[k * width..(k + 1) * width]);
        }
        change[0] = change.get(1).copied().unwrap_or(0.0);
        Some(Features {
            first_beat: first,
            n,
            low: accent(&low),
            harmony: accent(&change),
            mid: accent(&mid),
            spectra,
            bins: width,
        })
    }

    /// Score of each hypothesis "analysed beat `i` with `i mod bar == p` is beat 1" over the
    /// beats `lo..hi`.
    fn scores(&self, bar: usize, lo: usize, hi: usize, keep: impl Fn(usize) -> bool) -> Vec<f32> {
        let mean_where = |v: &[f32], pred: &dyn Fn(usize) -> bool| -> f32 {
            let (mut s, mut c) = (0.0f32, 0usize);
            for k in lo..hi.min(v.len()) {
                if keep(k) && pred(k) {
                    s += v[k];
                    c += 1;
                }
            }
            if c == 0 {
                0.0
            } else {
                s / c as f32
            }
        };
        (0..bar)
            .map(|p| {
                let pos = |k: usize| (k + bar - p) % bar;
                let accent_at = |v: &[f32]| mean_where(v, &|k| pos(k) == 0) - mean_where(v, &|k| pos(k) != 0);
                let backbeat = if bar == 4 {
                    mean_where(&self.mid, &|k| pos(k) % 2 == 1) - mean_where(&self.mid, &|k| pos(k) % 2 == 0)
                } else {
                    mean_where(&self.mid, &|k| pos(k) != 0) - mean_where(&self.mid, &|k| pos(k) == 0)
                };
                W_LOW * accent_at(&self.low) + W_HARMONY * accent_at(&self.harmony) + W_BACKBEAT * backbeat
            })
            .collect()
    }

    /// Phrase length (bars) and the bar (counted from the first analysed beat's bar) that starts
    /// a phrase, when the change between bars is periodic enough.
    fn phrase(&self, bar: usize, phase: usize) -> Option<(u8, u8)> {
        let bars = self.n.saturating_sub(phase) / bar;
        if bars < 24 {
            return None;
        }
        // Per-bar mean spectrum, energy and kick density.
        let mut bar_spec = vec![0.0f32; bars * self.bins];
        let mut energy = vec![0.0f32; bars];
        let mut kick = vec![0.0f32; bars];
        for j in 0..bars {
            for b in 0..bar {
                let k = phase + j * bar + b;
                let sp = self.spectra.get(k * self.bins..(k + 1) * self.bins)?;
                for (o, v) in bar_spec[j * self.bins..(j + 1) * self.bins].iter_mut().zip(sp) {
                    *o += *v / bar as f32;
                }
                kick[j] += (self.low.get(k).copied().unwrap_or(0.0) + 1.0) / bar as f32;
            }
            energy[j] =
                bar_spec[j * self.bins..(j + 1) * self.bins].iter().map(|v| v * v).sum::<f32>().sqrt();
        }
        // Novelty of a bar line: how different the next `CONTEXT` bars are from the previous
        // ones (Foote's checkerboard-kernel idea, "Automatic audio segmentation using a measure
        // of audio novelty", ICME 2000), in spectrum, energy and kick density. Comparing blocks
        // of bars, not single bars, keeps a bass line that changes every bar from drowning the
        // changes that mark a phrase.
        let mut novelty = vec![0.0f32; bars];
        let block = |from: usize, to: usize| -> (Vec<f32>, f32, f32) {
            let mut sp = vec![0.0f32; self.bins];
            let (mut e, mut kk) = (0.0f32, 0.0f32);
            for jj in from..to {
                for (o, v) in sp.iter_mut().zip(&bar_spec[jj * self.bins..(jj + 1) * self.bins]) {
                    *o += *v / (to - from) as f32;
                }
                e += energy[jj] / (to - from) as f32;
                kk += kick[jj] / (to - from) as f32;
            }
            (sp, e, kk)
        };
        for j in CONTEXT..bars.saturating_sub(CONTEXT - 1) {
            let (a, ea, ka) = block(j - CONTEXT, j);
            let (b, eb, kb) = block(j, j + CONTEXT);
            let d = cosine_distance(&a, &b);
            let e = ((eb + 1e-6) / (ea + 1e-6)).ln().abs();
            novelty[j] = d + 0.5 * e.min(2.0) + 0.5 * (kb - ka).abs().min(2.0);
        }
        let valid = CONTEXT..bars.saturating_sub(CONTEXT - 1);
        let count = valid.len().max(1) as f32;
        let mean = valid.clone().map(|j| novelty[j]).sum::<f32>() / count;
        let var = valid.clone().map(|j| (novelty[j] - mean) * (novelty[j] - mean)).sum::<f32>() / count;
        let notable = mean + 0.75 * var.sqrt();
        if mean <= 1e-4 {
            return None;
        }
        let mut best: Option<(f32, u8, u8)> = None;
        for p in [8usize, 16] {
            let mut seen = vec![0usize; p];
            let mut hits = vec![0usize; p];
            let mut sums = vec![0.0f32; p];
            for j in valid.clone() {
                seen[j % p] += 1;
                sums[j % p] += novelty[j];
                if novelty[j] >= notable {
                    hits[j % p] += 1;
                }
            }
            let (ph, _) =
                sums.iter().enumerate().fold((0, f32::MIN), |a, (i, v)| if *v > a.1 { (i, *v) } else { a });
            if seen[ph] < 3 {
                continue;
            }
            let consistency = hits[ph] as f32 / seen[ph] as f32;
            let contrast = (sums[ph] / seen[ph] as f32) / mean - 1.0;
            let conf = (1.0 - (-contrast.max(0.0)).exp()) * consistency;
            // The shorter phrase wins unless the longer one is clearly the better reading
            // (changes at every other 8-bar line are a 16-bar phrase).
            if conf >= MIN_CONFIDENCE && best.is_none_or(|b| conf > b.0 * 1.15) {
                best = Some((conf, p as u8, ph as u8));
            }
        }
        best.map(|(_, p, o)| (p, o))
    }
}
