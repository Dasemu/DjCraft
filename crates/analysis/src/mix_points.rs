//! Mix points: where a track really starts and ends, and where a DJ would mix into and out of it.
//!
//! Files often carry silence at the head and tail, and radio edits fade out over many seconds. An
//! automatic mix that starts the next track at 0:00 and begins the transition a fixed time before
//! the end of the file plays dead air, or overlaps two quiet tails. This module measures, from the
//! audio alone:
//!
//! * the **audible start and end**: the first and last moment the level is within
//!   [`RELATIVE_DB`] of the track's own loud parts (so a quiet acoustic track and a loud club track
//!   are judged by their own level, not one absolute threshold); isolated blips do not count;
//! * a **fade-out start**: where the level leaves the track's body and keeps falling toward the
//!   end (a fade at least [`MIN_FADE_SECS`] long that loses at least [`FADE_DROP_DB`]);
//!
//! and, with the track's beat grid, two suggestions ([`MixPoints::aligned`]):
//!
//! * **mix in**: the first bar line at or after the audible start (the start of a phrase when the
//!   analysis is confident about phrases and one begins within two bars);
//! * **mix out**: the last bar line before the track gets quiet: before the audible end, or a third
//!   of the way into a fade-out. An automatic transition should be over by then.
//!
//! The signal points do not depend on the grid, so a grid edited later re-aligns the suggestions
//! without measuring again.

use crate::TempoMap;
use serde::{Deserialize, Serialize};

/// Length of one level window (s).
const WINDOW_SECS: f64 = 0.05;
/// Length of one block for the fade analysis (s).
const BLOCK_SECS: f64 = 1.0;
/// The audible threshold, below the level of the track's loud parts (dB).
pub const RELATIVE_DB: f32 = 42.0;
/// The audible threshold never goes below this level (dBFS).
const FLOOR_DBFS: f32 = -80.0;
/// Below this level a window counts as digital silence (dBFS).
const SILENCE_DBFS: f32 = -100.0;
/// Percentile (0..1) of the window levels that stands for "the loud parts".
const LOUD_PERCENTILE: f64 = 0.8;
/// Of the 5 windows starting at a candidate, this many must be audible (no isolated blips).
const RUN_NEEDED: usize = 2;
const RUN_WINDOWS: usize = 5;
/// A fade-out must last at least this long (s).
pub const MIN_FADE_SECS: f64 = 4.0;
/// A fade-out loses at least this much from the body level by its last second (dB).
pub const FADE_DROP_DB: f32 = 12.0;
/// A block within this much of the body level still counts as the body (dB).
const BODY_DB: f32 = 2.0;
/// A step between fade blocks may rise by this much and still count as falling (dB).
const FADE_RISE_TOLERANCE_DB: f32 = 1.0;
/// Share of the fade's steps that must be falling.
const FADE_FALLING_SHARE: f64 = 0.8;
/// How far into a fade-out (share of its length) an automatic transition should be over.
pub const FADE_SHARE: f64 = 1.0 / 3.0;
/// A bar line this close before the audible start still counts as "at" it (s).
const ALIGN_TOLERANCE_SECS: f64 = 0.1;
/// A phrase start this many bars after the first bar line is preferred to it.
const PHRASE_REACH_BARS: f64 = 2.0;

/// Where a track starts and ends, and the suggested points to mix into and out of it (seconds of
/// track time).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct MixPoints {
    /// First audible moment.
    pub audible_start: f64,
    /// Last audible moment.
    pub audible_end: f64,
    /// Where a fade-out begins, if the track fades out.
    #[serde(default)]
    pub fade_out_start: Option<f64>,
    /// Suggested point to start the track at when mixing it in (a bar line).
    pub mix_in: f64,
    /// Suggested point by which a transition out of the track should be over (a bar line).
    pub mix_out: f64,
}

impl MixPoints {
    /// Where an automatic transition must be over: the audible end, or a share of the way into the
    /// fade-out.
    pub fn end_by(&self) -> f64 {
        match self.fade_out_start {
            Some(f) if f < self.audible_end => f + FADE_SHARE * (self.audible_end - f),
            _ => self.audible_end,
        }
    }

    /// These points with `mix_in` and `mix_out` worked out again for `grid` (none: the audible
    /// start and [`MixPoints::end_by`]).
    pub fn aligned(self, grid: Option<&TempoMap>) -> MixPoints {
        let end_by = self.end_by();
        let mut out = MixPoints { mix_in: self.audible_start, mix_out: end_by, ..self };
        let Some(g) = grid else { return out };
        let per = f64::from(g.beats_per_bar());
        // Mix in: the first bar line at or after the audible start.
        let from = self.audible_start - ALIGN_TOLERANCE_SECS;
        let mut first = g.bar_start_at_or_before(g.beat_at(from));
        if g.secs_of_beat(first) < from {
            first += per;
        }
        let phrase = u32::from(g.bars().phrase_bars);
        if !g.bars().is_guessed() && phrase >= 4 {
            let p = g.phrase_start_at_or_before(first + PHRASE_REACH_BARS * per, phrase);
            if p >= first {
                first = p;
            }
        }
        let mix_in = g.secs_of_beat(first);
        // Mix out: the last bar line at or before the point the transition must be over by.
        let mix_out = g.secs_of_beat(g.bar_start_at_or_before(g.beat_at(end_by)));
        let half = self.audible_start + 0.5 * (end_by - self.audible_start);
        if mix_in.is_finite() && mix_in >= self.audible_start - ALIGN_TOLERANCE_SECS && mix_in <= half {
            out.mix_in = mix_in.max(0.0);
        }
        if mix_out.is_finite() && mix_out > out.mix_in && mix_out <= end_by {
            out.mix_out = mix_out;
        }
        out
    }

    /// The points checked for use (stored values are not trusted): finite, in order, not
    /// negative. `None` when they cannot describe a track.
    pub fn sanitised(self) -> Option<MixPoints> {
        let (start, end) = (self.audible_start, self.audible_end);
        if !start.is_finite() || !end.is_finite() || start < 0.0 || end <= start {
            return None;
        }
        let fade = self.fade_out_start.filter(|f| f.is_finite() && *f > start && *f < end);
        let finite_or = |v: f64, d: f64| if v.is_finite() { v } else { d };
        let mix_in = finite_or(self.mix_in, start).clamp(start, end);
        let mix_out = finite_or(self.mix_out, end).clamp(mix_in, end);
        Some(MixPoints { fade_out_start: fade, mix_in, mix_out, ..self })
    }
}

/// Level in dB of each [`WINDOW_SECS`] window of `samples` (`channels` interleaved, downmixed).
fn window_levels(samples: &[f32], channels: usize, sample_rate: u32) -> (Vec<f32>, usize) {
    let win = ((f64::from(sample_rate) * WINDOW_SECS).round() as usize).max(1);
    let ch = channels.max(1);
    let scale = 1.0 / ch as f64;
    let levels = samples
        .chunks(win * ch)
        .map(|c| {
            let frames = c.chunks_exact(ch);
            let n = frames.len().max(1);
            let power = frames
                .map(|f| {
                    let m = f.iter().map(|s| f64::from(*s)).sum::<f64>() * scale;
                    m * m
                })
                .sum::<f64>()
                / n as f64;
            power_db(power)
        })
        .collect();
    (levels, win)
}

fn power_db(power: f64) -> f32 {
    (10.0 * (power + 1e-15).log10()) as f32
}

/// The `p` percentile (0..1) of `values` (not empty).
fn percentile(values: &[f32], p: f64) -> Option<f32> {
    let mut v: Vec<f32> = values.iter().copied().filter(|x| x.is_finite()).collect();
    if v.is_empty() {
        return None;
    }
    v.sort_by(f32::total_cmp);
    let i = ((v.len() - 1) as f64 * p.clamp(0.0, 1.0)).round() as usize;
    v.get(i).copied()
}

/// Whether the window run starting at `i` (forwards, or backwards when `back`) is audible.
fn audible_run(levels: &[f32], i: usize, thr: f32, back: bool) -> bool {
    let range: Vec<usize> = if back {
        (i.saturating_sub(RUN_WINDOWS - 1)..=i).collect()
    } else {
        (i..(i + RUN_WINDOWS).min(levels.len())).collect()
    };
    let need = RUN_NEEDED.min(range.len());
    levels.get(i).is_some_and(|l| *l >= thr) && range.iter().filter(|&&j| levels[j] >= thr).count() >= need
}

/// Measure the mix points of a track from its mono samples, aligned to `grid` when there is one.
/// `None` for silence or a file too short to measure.
pub fn detect(mono: &[f32], sample_rate: u32, grid: Option<&TempoMap>) -> Option<MixPoints> {
    detect_interleaved(mono, 1, sample_rate, grid)
}

/// [`detect`] on interleaved samples of `channels` channels (no downmixed copy is made).
pub fn detect_interleaved(
    samples: &[f32],
    channels: usize,
    sample_rate: u32,
    grid: Option<&TempoMap>,
) -> Option<MixPoints> {
    let ch = channels.max(1);
    if sample_rate == 0 || samples.len() < ch {
        return None;
    }
    let (levels, win) = window_levels(samples, ch, sample_rate);
    let win_secs = win as f64 / f64::from(sample_rate);
    let sounding: Vec<f32> = levels.iter().copied().filter(|l| *l > SILENCE_DBFS).collect();
    let loud = percentile(&sounding, LOUD_PERCENTILE)?;
    let thr = (loud - RELATIVE_DB).max(FLOOR_DBFS);
    let first = (0..levels.len()).find(|&i| audible_run(&levels, i, thr, false))?;
    let last = (0..levels.len()).rev().find(|&i| audible_run(&levels, i, thr, true))?;
    if last < first {
        return None;
    }
    let total = (samples.len() / ch) as f64 / f64::from(sample_rate);
    let audible_start = first as f64 * win_secs;
    let audible_end = ((last + 1) as f64 * win_secs).min(total);
    let fade_out_start = fade_out(&levels, first, last, win_secs);
    let points =
        MixPoints { audible_start, audible_end, fade_out_start, mix_in: audible_start, mix_out: audible_end };
    points.sanitised().map(|p| p.aligned(grid))
}

/// Where the level leaves the body of the track and keeps falling to the audible end.
fn fade_out(levels: &[f32], first: usize, last: usize, win_secs: f64) -> Option<f64> {
    let per_block = ((BLOCK_SECS / win_secs).round() as usize).max(1);
    let audible = levels.get(first..=last)?;
    // Block levels (power mean of the windows), the last partial block left out.
    let blocks: Vec<f32> = audible
        .chunks_exact(per_block)
        .map(|c| {
            let p = c.iter().map(|l| 10f64.powf(f64::from(*l) / 10.0)).sum::<f64>() / c.len() as f64;
            power_db(p)
        })
        .collect();
    if blocks.len() < 3 {
        return None;
    }
    let body = percentile(&blocks, LOUD_PERCENTILE)?;
    let k = blocks.iter().rposition(|b| *b >= body - BODY_DB)?;
    let fade = blocks.get(k + 1..)?;
    let fade_secs = fade.len() as f64 * BLOCK_SECS;
    if fade_secs < MIN_FADE_SECS {
        return None;
    }
    let end_level = *fade.last()?;
    if end_level > body - FADE_DROP_DB {
        return None;
    }
    let steps = fade.len().saturating_sub(1).max(1);
    let falling = fade.windows(2).filter(|w| w[1] <= w[0] + FADE_RISE_TOLERANCE_DB).count();
    if (falling as f64) < FADE_FALLING_SHARE * steps as f64 {
        return None;
    }
    Some((first as f64 * win_secs) + (k + 1) as f64 * BLOCK_SECS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BarInfo, BarSource};

    const SR: u32 = 22_050;

    /// A 120 BPM kick-like pulse over a quiet tone, `secs` long, with `amp(t)` as its envelope.
    fn track(secs: f64, amp: impl Fn(f64) -> f64) -> Vec<f32> {
        let n = (secs * f64::from(SR)) as usize;
        (0..n)
            .map(|i| {
                let t = i as f64 / f64::from(SR);
                let beat = (t * 2.0).fract();
                let kick = if beat < 0.08 {
                    (1.0 - beat / 0.08) * (t * 60.0 * std::f64::consts::TAU).sin()
                } else {
                    0.0
                };
                let tone = 0.3 * (t * 220.0 * std::f64::consts::TAU).sin();
                (amp(t) * (0.6 * kick + tone)) as f32
            })
            .collect()
    }

    fn grid(first_beat: f64) -> TempoMap {
        TempoMap::constant(120.0, first_beat).unwrap()
    }

    #[test]
    fn silence_at_the_head_and_tail_is_trimmed() {
        let mono = track(40.0, |t| if (5.0..30.0).contains(&t) { 1.0 } else { 0.0 });
        let m = detect(&mono, SR, None).unwrap();
        assert!(m.audible_start > 4.5 && m.audible_start < 5.5, "{m:?}");
        assert!(m.audible_end > 29.5 && m.audible_end < 30.5, "{m:?}");
        assert_eq!(m.fade_out_start, None, "an abrupt end is not a fade: {m:?}");
        assert!(m.mix_in >= m.audible_start && m.mix_out <= m.audible_end);
    }

    #[test]
    fn the_threshold_follows_the_track_level() {
        // The same shape 40 dB quieter: a fixed threshold would call it silence.
        let quiet = track(30.0, |t| if (3.0..25.0).contains(&t) { 0.01 } else { 0.0 });
        let m = detect(&quiet, SR, None).unwrap();
        assert!(m.audible_start > 2.5 && m.audible_start < 3.5, "{m:?}");
        assert!(m.audible_end > 24.5 && m.audible_end < 25.5, "{m:?}");
        // Faint noise far below the music does not count as the start.
        let noisy = track(30.0, |t| if (3.0..25.0).contains(&t) { 1.0 } else { 0.0005 });
        let n = detect(&noisy, SR, None).unwrap();
        assert!(n.audible_start > 2.5 && n.audible_end < 25.5, "{n:?}");
    }

    #[test]
    fn an_isolated_click_before_the_music_is_not_its_start() {
        let mut mono = track(30.0, |t| if t >= 6.0 { 1.0 } else { 0.0 });
        mono[SR as usize] = 0.9; // one sample at 1 s
        let m = detect(&mono, SR, None).unwrap();
        assert!(m.audible_start > 5.5, "{m:?}");
    }

    #[test]
    fn a_linear_fade_out_is_found_and_the_transition_ends_inside_it() {
        // Full level until 30 s, then a 15 s linear fade to silence.
        let mono = track(50.0, |t| if t < 30.0 { 1.0 } else { (1.0 - (t - 30.0) / 15.0).max(0.0) });
        let m = detect(&mono, SR, None).unwrap();
        let fade = m.fade_out_start.expect("fade found");
        assert!(fade > 28.0 && fade < 34.0, "{m:?}");
        assert!(m.audible_end > fade + MIN_FADE_SECS, "{m:?}");
        assert!(m.end_by() > fade && m.end_by() < m.audible_end, "{m:?}");
        assert!(m.mix_out <= m.end_by());
    }

    #[test]
    fn steady_level_and_a_breakdown_are_not_fades() {
        let steady = track(40.0, |_| 1.0);
        assert_eq!(detect(&steady, SR, None).unwrap().fade_out_start, None);
        // A quiet breakdown, then full level again to the end.
        let breakdown = track(40.0, |t| if (20.0..30.0).contains(&t) { 0.1 } else { 1.0 });
        assert_eq!(detect(&breakdown, SR, None).unwrap().fade_out_start, None);
    }

    #[test]
    fn mix_points_land_on_bar_lines_of_the_grid() {
        // Music from 3.1 s to 33 s; 120 BPM beats from 0.1 s, so bars every 2 s from 0.1 s.
        let mono = track(40.0, |t| if (3.1..33.0).contains(&t) { 1.0 } else { 0.0 });
        let g = grid(0.1);
        let m = detect(&mono, SR, Some(&g)).unwrap();
        let on_bar = |t: f64| ((t - 0.1) / 2.0 - ((t - 0.1) / 2.0).round()).abs() < 1e-6;
        assert!(on_bar(m.mix_in) && on_bar(m.mix_out), "{m:?}");
        assert!(m.mix_in >= m.audible_start - ALIGN_TOLERANCE_SECS, "{m:?}");
        assert!(m.mix_in - m.audible_start < 2.0, "the first bar line, not a later one: {m:?}");
        assert!(m.mix_out <= m.audible_end && m.audible_end - m.mix_out < 2.0, "{m:?}");
    }

    #[test]
    fn a_confident_phrase_start_is_preferred_when_close() {
        let mono = track(80.0, |t| if t >= 3.1 { 1.0 } else { 0.0 });
        let plain = grid(0.1);
        // 4-bar phrases whose boundary falls one bar after the first bar line past 3.1 s.
        let bars = BarInfo {
            source: BarSource::Detected,
            confidence: 0.9,
            phrase_bars: 4,
            phrase_offset: 3,
            ..Default::default()
        };
        let phrased = grid(0.1).with_bars(bars);
        let a = detect(&mono, SR, Some(&plain)).unwrap();
        let b = detect(&mono, SR, Some(&phrased)).unwrap();
        assert!(b.mix_in > a.mix_in, "{a:?} {b:?}");
        assert!(b.mix_in - a.mix_in <= 2.0 * 2.0 + 1e-6, "within two bars: {a:?} {b:?}");
    }

    #[test]
    fn a_new_grid_realigns_without_measuring_again() {
        let mono = track(40.0, |t| if (3.1..33.0).contains(&t) { 1.0 } else { 0.0 });
        let m = detect(&mono, SR, Some(&grid(0.1))).unwrap();
        let moved = m.aligned(Some(&grid(0.6)));
        assert_eq!((moved.audible_start, moved.audible_end), (m.audible_start, m.audible_end));
        assert!((moved.mix_in - m.mix_in).abs() > 0.2, "{m:?} {moved:?}");
        let loose = m.aligned(None);
        assert_eq!(loose.mix_in, m.audible_start);
        assert_eq!(loose.mix_out, m.end_by());
    }

    #[test]
    fn interleaved_stereo_measures_like_its_downmix() {
        let mono = track(30.0, |t| if (2.0..25.0).contains(&t) { 1.0 } else { 0.0 });
        let stereo: Vec<f32> = mono.iter().flat_map(|s| [*s, *s]).collect();
        assert_eq!(detect_interleaved(&stereo, 2, SR, None), detect(&mono, SR, None));
    }

    #[test]
    fn silence_and_hostile_values_give_nothing() {
        assert_eq!(detect(&[], SR, None), None);
        assert_eq!(detect(&vec![0.0; SR as usize * 5], SR, None), None);
        assert_eq!(detect(&[0.5; 100], 0, None), None);
        let bad = MixPoints {
            audible_start: f64::NAN,
            audible_end: 10.0,
            fade_out_start: None,
            mix_in: 0.0,
            mix_out: 1.0,
        };
        assert_eq!(bad.sanitised(), None);
        let backwards = MixPoints {
            audible_start: 9.0,
            audible_end: 3.0,
            fade_out_start: None,
            mix_in: 0.0,
            mix_out: 1.0,
        };
        assert_eq!(backwards.sanitised(), None);
        let wild = MixPoints {
            audible_start: 1.0,
            audible_end: 10.0,
            fade_out_start: Some(50.0),
            mix_in: -4.0,
            mix_out: 99.0,
        };
        let s = wild.sanitised().unwrap();
        assert!(s.mix_in >= s.audible_start && s.mix_out <= s.audible_end && s.fade_out_start.is_none());
    }
}
