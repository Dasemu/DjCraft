//! Tempo maps: the beat grid of a track, constant or variable.
//!
//! A [`TempoMap`] is an ordered list of [`TempoAnchor`]s. Each anchor says "at `secs` the music is
//! at beat `beat`, and from here the tempo is `bpm`". Between two anchors the tempo is constant
//! (beat position is linear in time); before the first anchor the first tempo extends backwards,
//! after the last one the last tempo extends to the end of the track. A constant-tempo track is
//! the one-anchor case, so sync, quantise, loops and the waveform have one code path.
//!
//! The beat positions of consecutive anchors fix the tempo between them, so every anchor but the
//! last derives its `bpm` from its neighbour (`60 · Δbeat / Δsecs`); only the last anchor's `bpm`
//! is free. [`TempoMap::new`] enforces that, and deserialisation goes through it, so a map read
//! from a library file is checked like any other hostile input.
//!
//! Lookups take an optional segment hint (`&mut usize`): the audio thread keeps the index of the
//! segment under the playhead and the lookup only looks at that segment and its neighbours before
//! falling back to a binary search. Nothing here allocates except the editing functions, which
//! build a new map and run on the UI side.

use crate::bars::BarInfo;
use serde::{Deserialize, Serialize};

/// Lowest tempo a map may have (BPM).
pub const MIN_BPM: f64 = 20.0;
/// Highest tempo a map may have (BPM).
pub const MAX_BPM: f64 = 400.0;
/// Most anchors a map may have (hostile input is refused beyond this).
pub const MAX_ANCHORS: usize = 4096;
/// Two anchors closer than this (seconds) are refused.
pub const MIN_ANCHOR_GAP_SECS: f64 = 0.05;

/// One point of a tempo map.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TempoAnchor {
    /// Position in seconds from the start of the track.
    pub secs: f64,
    /// Beat number at that position (usually whole; beat 0 is the grid's first beat).
    pub beat: f64,
    /// Tempo of the segment that starts here, in beats per minute.
    pub bpm: f64,
}

/// A beat grid: one anchor for a constant tempo, several for a tempo that changes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "RawTempoMap")]
pub struct TempoMap {
    anchors: Vec<TempoAnchor>,
    /// Which beat is beat 1 of a bar and how many beats a bar has (see [`crate::bars`]); a map
    /// stored before bars existed reads as the default: first beat, four beats, guessed.
    #[serde(default)]
    pub(crate) bars: BarInfo,
}

#[derive(Deserialize)]
struct RawTempoMap {
    anchors: Vec<TempoAnchor>,
    #[serde(default)]
    bars: BarInfo,
}

impl TryFrom<RawTempoMap> for TempoMap {
    type Error = &'static str;
    fn try_from(raw: RawTempoMap) -> Result<Self, Self::Error> {
        let last_bpm = raw.anchors.last().map(|a| a.bpm).ok_or("a tempo map needs an anchor")?;
        if raw.anchors.len() > MAX_ANCHORS {
            return Err("too many tempo anchors");
        }
        let points: Vec<(f64, f64)> = raw.anchors.iter().map(|a| (a.secs, a.beat)).collect();
        TempoMap::new(&points, last_bpm).map(|m| m.with_bars(raw.bars)).ok_or("invalid tempo map")
    }
}

#[inline]
fn bpm_ok(bpm: f64) -> bool {
    bpm.is_finite() && (MIN_BPM..=MAX_BPM).contains(&bpm)
}

impl TempoMap {
    /// Build a map from `(secs, beat)` points (sorted by time) and the tempo after the last one.
    /// Returns `None` when the points are not strictly increasing in time and beat, are too close,
    /// are not finite, are too many, or imply a tempo outside [`MIN_BPM`]..=[`MAX_BPM`].
    pub fn new(points: &[(f64, f64)], last_bpm: f64) -> Option<TempoMap> {
        if points.is_empty() || points.len() > MAX_ANCHORS || !bpm_ok(last_bpm) {
            return None;
        }
        let mut anchors = Vec::with_capacity(points.len());
        for (i, &(secs, beat)) in points.iter().enumerate() {
            if !secs.is_finite() || !beat.is_finite() {
                return None;
            }
            let bpm = match points.get(i + 1) {
                Some(&(s1, b1)) => {
                    let ds = s1 - secs;
                    let db = b1 - beat;
                    if ds < MIN_ANCHOR_GAP_SECS || db <= 0.0 {
                        return None;
                    }
                    60.0 * db / ds
                }
                None => last_bpm,
            };
            if !bpm_ok(bpm) {
                return None;
            }
            anchors.push(TempoAnchor { secs, beat, bpm });
        }
        Some(TempoMap { anchors, bars: BarInfo::default() })
    }

    /// A constant tempo with beat 0 at `first_beat_secs`.
    pub fn constant(bpm: f64, first_beat_secs: f64) -> Option<TempoMap> {
        TempoMap::new(&[(first_beat_secs, 0.0)], bpm)
    }

    /// The anchors, in time order (never empty).
    pub fn anchors(&self) -> &[TempoAnchor] {
        &self.anchors
    }

    /// Number of anchors (at least 1).
    pub fn len(&self) -> usize {
        self.anchors.len()
    }

    /// Always false: a map has at least one anchor. (Present for API symmetry with `len`.)
    pub fn is_empty(&self) -> bool {
        self.anchors.is_empty()
    }

    /// Whether the tempo changes (more than one anchor).
    pub fn is_variable(&self) -> bool {
        self.anchors.len() > 1
    }

    /// The first anchor.
    #[inline]
    fn first(&self) -> TempoAnchor {
        self.anchors.first().copied().unwrap_or(TempoAnchor { secs: 0.0, beat: 0.0, bpm: 120.0 })
    }

    /// Anchor `i` (clamped into range).
    #[inline]
    fn at(&self, i: usize) -> TempoAnchor {
        let i = i.min(self.anchors.len().saturating_sub(1));
        self.anchors.get(i).copied().unwrap_or_else(|| self.first())
    }

    /// Position of the first anchor in seconds.
    pub fn first_anchor_secs(&self) -> f64 {
        self.first().secs
    }

    /// Time of the first beat at or after the start of the track (beat numbers are whole there).
    pub fn first_beat_secs(&self) -> f64 {
        let b = self.beat_at(0.0).ceil();
        self.secs_of_beat(b)
    }

    // ------------------------------------------------------------------
    // Segment lookup
    // ------------------------------------------------------------------

    /// Index of the segment containing time `t`: the last anchor at or before `t` (0 before the
    /// first anchor). `hint` is a likely answer (the previous lookup's); it is checked first.
    #[inline]
    pub fn segment_at_secs(&self, t: f64, hint: usize) -> usize {
        let n = self.anchors.len();
        if n <= 1 {
            return 0;
        }
        let inside = |i: usize| -> bool {
            let a = self.at(i);
            (i == 0 || t >= a.secs) && (i + 1 >= n || t < self.at(i + 1).secs)
        };
        let h = hint.min(n - 1);
        if inside(h) {
            return h;
        }
        if h + 1 < n && inside(h + 1) {
            return h + 1;
        }
        if h > 0 && inside(h - 1) {
            return h - 1;
        }
        // Binary search: first anchor after t, minus one.
        self.anchors.partition_point(|a| a.secs <= t).saturating_sub(1)
    }

    /// Index of the segment containing beat position `b` (see [`TempoMap::segment_at_secs`]).
    #[inline]
    pub fn segment_at_beat(&self, b: f64, hint: usize) -> usize {
        let n = self.anchors.len();
        if n <= 1 {
            return 0;
        }
        let inside = |i: usize| -> bool {
            let a = self.at(i);
            (i == 0 || b >= a.beat) && (i + 1 >= n || b < self.at(i + 1).beat)
        };
        let h = hint.min(n - 1);
        if inside(h) {
            return h;
        }
        if h + 1 < n && inside(h + 1) {
            return h + 1;
        }
        if h > 0 && inside(h - 1) {
            return h - 1;
        }
        self.anchors.partition_point(|a| a.beat <= b).saturating_sub(1)
    }

    // ------------------------------------------------------------------
    // Conversions (with a segment hint)
    // ------------------------------------------------------------------

    /// Beat position at time `t` (fractional; negative before beat 0), updating `hint`.
    #[inline]
    pub fn beat_at_hinted(&self, t: f64, hint: &mut usize) -> f64 {
        *hint = self.segment_at_secs(t, *hint);
        let a = self.at(*hint);
        a.beat + (t - a.secs) * a.bpm / 60.0
    }

    /// Time of beat position `b`, updating `hint`.
    #[inline]
    pub fn secs_of_beat_hinted(&self, b: f64, hint: &mut usize) -> f64 {
        *hint = self.segment_at_beat(b, *hint);
        let a = self.at(*hint);
        a.secs + (b - a.beat) * 60.0 / a.bpm
    }

    /// Local tempo at time `t`, updating `hint`.
    #[inline]
    pub fn bpm_at_hinted(&self, t: f64, hint: &mut usize) -> f64 {
        *hint = self.segment_at_secs(t, *hint);
        self.at(*hint).bpm
    }

    // ------------------------------------------------------------------
    // Conversions (no hint)
    // ------------------------------------------------------------------

    /// Beat position at time `t`.
    pub fn beat_at(&self, t: f64) -> f64 {
        self.beat_at_hinted(t, &mut 0)
    }

    /// Time of beat position `b`.
    pub fn secs_of_beat(&self, b: f64) -> f64 {
        self.secs_of_beat_hinted(b, &mut 0)
    }

    /// Local tempo at time `t`.
    pub fn bpm_at(&self, t: f64) -> f64 {
        self.bpm_at_hinted(t, &mut 0)
    }

    /// Phase within the beat at `t`, in `0.0..1.0`.
    pub fn phase_at(&self, t: f64) -> f64 {
        self.beat_at(t).rem_euclid(1.0)
    }

    /// Time of the beat nearest `t`.
    pub fn nearest_beat_secs(&self, t: f64) -> f64 {
        self.secs_of_beat(self.beat_at(t).round())
    }

    /// Time of the first beat strictly after `t`.
    pub fn next_beat_secs(&self, t: f64) -> f64 {
        let b = self.beat_at(t);
        let mut n = b.ceil();
        if n - b < 1e-9 {
            n += 1.0;
        }
        self.secs_of_beat(n)
    }

    /// Time of the last beat strictly before `t`.
    pub fn prev_beat_secs(&self, t: f64) -> f64 {
        let b = self.beat_at(t);
        let mut p = b.floor();
        if b - p < 1e-9 {
            p -= 1.0;
        }
        self.secs_of_beat(p)
    }

    /// The tempo that covers most of `0..duration_secs` (duration-weighted median of the
    /// segments). This is the one number the library, the browser and BPM exports show.
    pub fn dominant_bpm(&self, duration_secs: f64) -> f64 {
        if self.anchors.len() == 1 {
            return self.first().bpm;
        }
        let mut parts: Vec<(f64, f64)> = Vec::with_capacity(self.anchors.len());
        for (i, a) in self.anchors.iter().enumerate() {
            let start = if i == 0 { 0.0f64.min(a.secs) } else { a.secs };
            let end = self.anchors.get(i + 1).map(|n| n.secs).unwrap_or(duration_secs.max(a.secs));
            parts.push((a.bpm, (end - start).max(0.0)));
        }
        let total: f64 = parts.iter().map(|p| p.1).sum();
        if total <= 0.0 {
            return self.first().bpm;
        }
        parts.sort_by(|x, y| x.0.total_cmp(&y.0));
        let mut acc = 0.0;
        for (bpm, w) in &parts {
            acc += w;
            if acc >= total / 2.0 {
                return *bpm;
            }
        }
        self.first().bpm
    }

    // ------------------------------------------------------------------
    // Edits (each returns a new map, or `None` when the edit is not possible)
    // ------------------------------------------------------------------

    fn points(&self) -> Vec<(f64, f64)> {
        self.anchors.iter().map(|a| (a.secs, a.beat)).collect()
    }

    /// A map from `points` that keeps this map's bar structure.
    fn rebuilt(&self, points: &[(f64, f64)], last_bpm: f64) -> Option<TempoMap> {
        TempoMap::new(points, last_bpm).map(|m| m.with_bars(self.bars))
    }

    fn last_bpm(&self) -> f64 {
        self.anchors.last().map(|a| a.bpm).unwrap_or(120.0)
    }

    /// The whole grid moved by `delta_secs` (negative = earlier).
    pub fn shifted(&self, delta_secs: f64) -> Option<TempoMap> {
        if !delta_secs.is_finite() {
            return None;
        }
        let pts: Vec<(f64, f64)> = self.anchors.iter().map(|a| (a.secs + delta_secs, a.beat)).collect();
        self.rebuilt(&pts, self.last_bpm())
    }

    /// Every tempo multiplied by `factor` (2 = double, 0.5 = halve); the first anchor stays put.
    pub fn scaled(&self, factor: f64) -> Option<TempoMap> {
        if !factor.is_finite() || factor <= 0.0 {
            return None;
        }
        let b0 = self.first().beat;
        let pts: Vec<(f64, f64)> =
            self.anchors.iter().map(|a| (a.secs, b0 + (a.beat - b0) * factor)).collect();
        self.rebuilt(&pts, self.last_bpm() * factor)
            .map(|m| m.with_bars(BarInfo { beats_per_bar: self.bars.beats_per_bar, ..BarInfo::default() }))
    }

    /// Set the tempo of the segment containing `t`.
    ///
    /// The last segment (and a constant grid) takes `bpm` exactly. A segment between two anchors
    /// must hold a whole number of beats, so it gets the whole beat count closest to `bpm` and the
    /// beat numbers of the later anchors move by the difference; their times do not move, so the
    /// rest of the grid stays where the music is. Returns `None` when nothing would change.
    pub fn with_segment_bpm(&self, t: f64, bpm: f64) -> Option<TempoMap> {
        if !bpm_ok(bpm) {
            return None;
        }
        let i = self.segment_at_secs(t, 0);
        let n = self.anchors.len();
        if i + 1 >= n {
            let out = self.rebuilt(&self.points(), bpm)?;
            return (out != *self).then_some(out);
        }
        let (a, b) = (self.at(i), self.at(i + 1));
        let old_beats = b.beat - a.beat;
        let new_beats = ((b.secs - a.secs) * bpm / 60.0).round().max(1.0);
        let delta = new_beats - old_beats;
        if delta.abs() < 1e-9 {
            return None;
        }
        let pts: Vec<(f64, f64)> = self
            .anchors
            .iter()
            .enumerate()
            .map(|(k, x)| (x.secs, if k > i { x.beat + delta } else { x.beat }))
            .collect();
        self.rebuilt(&pts, self.last_bpm())
    }

    /// The tempo of the segment at `t` changed by `delta` BPM (rounded to 1/1000 BPM so repeated
    /// small steps don't accumulate float noise). See [`TempoMap::with_segment_bpm`].
    pub fn with_bpm_adjusted(&self, t: f64, delta: f64) -> Option<TempoMap> {
        let bpm = ((self.bpm_at(t) + delta) * 1000.0).round() / 1000.0;
        self.with_segment_bpm(t, bpm)
    }

    /// Put a beat at `t`. A constant grid moves its anchor there (beat 0); a variable grid moves
    /// as a whole so that its nearest beat lands on `t`.
    pub fn with_first_beat_at(&self, t: f64) -> Option<TempoMap> {
        if !t.is_finite() {
            return None;
        }
        if self.anchors.len() == 1 {
            // Beat 0 moves to `t`, which was the old beat `n0`: the bar lines stay on the same
            // physical beats, so the offset moves with the numbering.
            let n0 = self.beat_at(t).round() as i64;
            let bars = BarInfo {
                offset: (self.bar_offset() - n0).rem_euclid(i64::from(self.beats_per_bar())) as u8,
                ..self.bars
            };
            return TempoMap::new(&[(t, 0.0)], self.first().bpm).map(|m| m.with_bars(bars));
        }
        self.shifted(t - self.nearest_beat_secs(t))
    }

    /// Add an anchor at `t`: the grid's nearest beat is pinned to `t` and the tempo of the
    /// segments on either side follows. Refused within [`MIN_ANCHOR_GAP_SECS`] of another anchor,
    /// on a beat number another anchor already has, or when a tempo would leave the valid range.
    pub fn with_anchor_added(&self, t: f64) -> Option<TempoMap> {
        if !t.is_finite() || self.anchors.len() >= MAX_ANCHORS {
            return None;
        }
        if self.anchors.iter().any(|a| (a.secs - t).abs() < MIN_ANCHOR_GAP_SECS) {
            return None;
        }
        let beat = self.beat_at(t).round();
        if self.anchors.iter().any(|a| (a.beat - beat).abs() < 1e-9) {
            return None;
        }
        let mut pts = self.points();
        let at = pts.partition_point(|p| p.0 < t);
        pts.insert(at, (t, beat));
        // A new last anchor starts a segment at the tempo the grid had there.
        let last = if at + 1 == pts.len() { self.bpm_at(t) } else { self.last_bpm() };
        self.rebuilt(&pts, last)
    }

    /// Move anchor `index` to `t`; the beat number stays, the tempo of the segments on either
    /// side follows. Refused when it would pass or come too close to a neighbour.
    pub fn with_anchor_moved(&self, index: usize, t: f64) -> Option<TempoMap> {
        if index >= self.anchors.len() || !t.is_finite() {
            return None;
        }
        let mut pts = self.points();
        if let Some(p) = pts.get_mut(index) {
            p.0 = t;
        }
        self.rebuilt(&pts, self.last_bpm())
    }

    /// Remove anchor `index`. The last anchor of a grid cannot be removed.
    pub fn with_anchor_removed(&self, index: usize) -> Option<TempoMap> {
        if self.anchors.len() <= 1 || index >= self.anchors.len() {
            return None;
        }
        let mut pts = self.points();
        pts.remove(index);
        // Removing the last anchor: the segment before it keeps the tempo it had.
        let last = if index + 1 == self.anchors.len() { self.at(index - 1).bpm } else { self.last_bpm() };
        self.rebuilt(&pts, last)
    }

    /// Index of the anchor closest to `t`.
    pub fn nearest_anchor(&self, t: f64) -> usize {
        let i = self.segment_at_secs(t, 0);
        match self.anchors.get(i + 1) {
            Some(n) if (n.secs - t).abs() < (self.at(i).secs - t).abs() => i + 1,
            _ => i,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64, eps: f64) -> bool {
        (a - b).abs() < eps
    }

    fn two_tempo() -> TempoMap {
        // 120 BPM for 8 beats (4 s), then 100 BPM.
        TempoMap::new(&[(1.0, 0.0), (5.0, 8.0)], 100.0).unwrap()
    }

    #[test]
    fn constant_map_matches_rigid_grid() {
        let m = TempoMap::constant(120.0, 0.25).unwrap();
        assert!(!m.is_variable());
        assert!(close(m.beat_at(1.25), 2.0, 1e-12));
        assert!(close(m.secs_of_beat(-1.0), -0.25, 1e-12));
        assert!(close(m.phase_at(0.5), 0.5, 1e-12));
        assert!(close(m.nearest_beat_secs(0.76), 0.75, 1e-12));
        assert!(close(m.next_beat_secs(0.75), 1.25, 1e-12));
        assert!(close(m.prev_beat_secs(0.75), 0.25, 1e-12));
        assert!(close(m.first_beat_secs(), 0.25, 1e-12));
    }

    #[test]
    fn conversions_round_trip_across_segments() {
        let m = two_tempo();
        assert!(close(m.bpm_at(2.0), 120.0, 1e-9));
        assert!(close(m.bpm_at(9.0), 100.0, 1e-9));
        // Before the first anchor the first tempo extends backwards.
        assert!(close(m.beat_at(0.5), -1.0, 1e-9));
        // After the change, beats are 0.6 s apart.
        assert!(close(m.secs_of_beat(9.0) - m.secs_of_beat(8.0), 0.6, 1e-9));
        let mut hint = 0;
        for i in 0..400 {
            let t = -1.0 + i as f64 * 0.05;
            let b = m.beat_at_hinted(t, &mut hint);
            let mut h2 = hint;
            assert!(close(m.secs_of_beat_hinted(b, &mut h2), t, 1e-9), "t {t}");
            assert_eq!(hint, m.segment_at_secs(t, 0));
        }
        // A stale hint still gives the right answer.
        assert!(close(m.beat_at_hinted(9.0, &mut 7), m.beat_at(9.0), 1e-12));
    }

    #[test]
    fn hostile_maps_are_refused() {
        assert!(TempoMap::new(&[], 120.0).is_none());
        assert!(TempoMap::constant(f64::NAN, 0.0).is_none());
        assert!(TempoMap::constant(5.0, 0.0).is_none());
        assert!(TempoMap::new(&[(1.0, 0.0), (1.0, 4.0)], 120.0).is_none()); // same time
        assert!(TempoMap::new(&[(2.0, 0.0), (1.0, 4.0)], 120.0).is_none()); // backwards
        assert!(TempoMap::new(&[(0.0, 0.0), (1.0, 0.0)], 120.0).is_none()); // no beats between
        assert!(TempoMap::new(&[(0.0, 0.0), (0.1, 100.0)], 120.0).is_none()); // 60000 BPM
        let json = r#"{"anchors":[{"secs":0.0,"beat":0.0,"bpm":120.0},{"secs":-1.0,"beat":2.0,"bpm":9.0}]}"#;
        assert!(serde_json::from_str::<TempoMap>(json).is_err());
        assert!(serde_json::from_str::<TempoMap>(r#"{"anchors":[]}"#).is_err());
        // A stored map whose interior tempo disagrees with its anchors is normalised.
        let json = r#"{"anchors":[{"secs":0.0,"beat":0.0,"bpm":999.0},{"secs":2.0,"beat":4.0,"bpm":90.0}]}"#;
        let m: TempoMap = serde_json::from_str(json).unwrap();
        assert!(close(m.anchors()[0].bpm, 120.0, 1e-9));
        let back: TempoMap = serde_json::from_str(&serde_json::to_string(&m).unwrap()).unwrap();
        assert_eq!(back, m);
    }

    #[test]
    fn dominant_bpm_is_the_longest_tempo() {
        let m = two_tempo(); // 120 for 5 s (incl. the lead-in), 100 for the rest
        assert!(close(m.dominant_bpm(60.0), 100.0, 1e-9));
        assert!(close(m.dominant_bpm(7.0), 120.0, 1e-9));
        assert!(close(TempoMap::constant(128.0, 0.1).unwrap().dominant_bpm(300.0), 128.0, 1e-12));
    }

    #[test]
    fn grid_shift_scale_and_adjust() {
        // (Moved here from the engine with the edits themselves.)
        let g = TempoMap::constant(120.0, 0.0).unwrap();
        let g = g.shifted(0.0025).unwrap().shifted(-0.0005).unwrap();
        assert!(close(g.first_anchor_secs(), 0.002, 1e-12));
        let g = g.scaled(2.0).unwrap();
        assert_eq!(g.bpm_at(0.0), 240.0);
        let g = g.scaled(0.5).unwrap().scaled(0.5).unwrap();
        assert_eq!(g.bpm_at(0.0), 60.0);
        assert!(g.scaled(0.25).is_none(), "15 BPM is out of range");
        let mut g = g.scaled(2.0).unwrap();
        for _ in 0..10 {
            g = g.with_bpm_adjusted(0.0, 0.01).unwrap();
        }
        assert_eq!(g.bpm_at(0.0), 120.1);
        let g = g.with_bpm_adjusted(0.0, -0.1).unwrap();
        assert_eq!(g.bpm_at(0.0), 120.0);
        // Tempo edits keep the anchor.
        assert!(close(g.first_anchor_secs(), 0.002, 1e-12));
        // Scaling a variable map keeps its shape.
        let v = two_tempo().scaled(2.0).unwrap();
        assert!(close(v.bpm_at(2.0), 240.0, 1e-9) && close(v.bpm_at(9.0), 200.0, 1e-9));
        assert!(close(v.anchors()[1].secs, 5.0, 1e-12));
    }

    #[test]
    fn first_beat_here() {
        let g = TempoMap::constant(120.0, 0.0).unwrap().with_first_beat_at(0.3).unwrap();
        assert!(close(g.first_anchor_secs(), 0.3, 1e-12));
        // A variable grid moves as a whole so a beat lands there.
        let v = two_tempo().with_first_beat_at(7.0).unwrap();
        assert!(close(v.nearest_beat_secs(7.0), 7.0, 1e-9));
        assert!(close(v.anchors()[1].secs - v.anchors()[0].secs, 4.0, 1e-9));
    }

    #[test]
    fn anchor_edits() {
        let g = TempoMap::constant(120.0, 0.0).unwrap();
        // Playhead on the real 9th beat, 40 ms after the grid's: the grid bends to meet it.
        let g = g.with_anchor_added(4.04).unwrap();
        assert!(g.is_variable());
        assert!(close(g.beat_at(4.04), 8.0, 1e-9));
        assert!(g.bpm_at(1.0) < 120.0, "first segment slowed: {}", g.bpm_at(1.0));
        assert!(close(g.bpm_at(10.0), 120.0, 1e-9), "after the new anchor the tempo is unchanged");
        // Too close to an existing anchor, or on the same beat: refused.
        assert!(g.with_anchor_added(4.06).is_none());
        assert!(g.with_anchor_added(4.2).is_none());
        // Move it: tempo on both sides follows, the beat number stays.
        let m = g.with_anchor_moved(1, 4.0).unwrap();
        assert!(close(m.bpm_at(1.0), 120.0, 1e-9));
        assert!(close(m.beat_at(4.0), 8.0, 1e-9));
        assert!(g.with_anchor_moved(1, -1.0).is_none(), "cannot pass the first anchor");
        assert_eq!(g.nearest_anchor(3.0), 1);
        assert_eq!(g.nearest_anchor(1.0), 0);
        // Delete it, then the last one cannot go.
        let d = g.with_anchor_removed(1).unwrap();
        assert!(!d.is_variable());
        assert!(d.with_anchor_removed(0).is_none());
    }

    #[test]
    fn segment_bpm_keeps_later_anchors_in_place() {
        let m = TempoMap::new(&[(0.0, 0.0), (4.0, 8.0), (10.0, 18.0)], 100.0).unwrap();
        // Interior segment (4 s): 125 BPM is not a whole number of beats; 8.33 → 8 beats → 120.
        assert!(m.with_segment_bpm(1.0, 125.0).is_none(), "rounds back to the same beat count");
        let e = m.with_segment_bpm(1.0, 135.0).unwrap(); // 9 beats in 4 s
        assert!(close(e.bpm_at(1.0), 135.0, 1e-9));
        assert!(close(e.anchors()[1].secs, 4.0, 1e-12) && close(e.anchors()[2].secs, 10.0, 1e-12));
        assert!(close(e.bpm_at(5.0), 100.0, 1e-9), "the next segment is untouched");
        // The last segment takes the value exactly.
        let l = m.with_segment_bpm(20.0, 101.5).unwrap();
        assert!(close(l.bpm_at(20.0), 101.5, 1e-12));
        assert!(m.with_segment_bpm(20.0, 1000.0).is_none());
    }
}
