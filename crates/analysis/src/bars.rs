//! Bars on a beat grid: which beat is beat 1, how many beats make a bar, and where phrases start.
//!
//! A [`crate::TempoMap`] numbers its beats; [`BarInfo`] says which of those beat numbers is the
//! first beat of a bar. It is one value for the whole map: the bar phase holds across every
//! anchor, so a tempo change does not move the downbeat unless the grid is edited to say so.
//! A library row or a grid from before bars existed reads as [`BarInfo::default`]: four beats per
//! bar, the grid's first beat is beat 1, and [`BarSource::Guessed`] so that no screen presents it
//! as detected.
//!
//! This file also holds the bar queries and edits of `TempoMap` (bar lines, nearest downbeat,
//! phrase starts, "set the downbeat here", shifting the bar phase).

use crate::tempo_map::TempoMap;
use serde::{Deserialize, Serialize};

/// Fewest beats in a bar a map accepts.
pub const MIN_BEATS_PER_BAR: u8 = 2;
/// Most beats in a bar a map accepts.
pub const MAX_BEATS_PER_BAR: u8 = 12;
/// Phrase lengths (in bars) the analysis reports.
pub const PHRASE_LENGTHS: [u8; 3] = [4, 8, 16];

/// Where the bar position of a grid came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BarSource {
    /// Nobody knows: beat 1 is the grid's first beat and the bar has four beats (the behaviour
    /// from before bars were analysed). Screens say "bar position guessed" for this.
    #[default]
    Guessed,
    /// The analysis found the downbeat with enough confidence to trust it.
    Detected,
    /// Another application's beat grid said where beat 1 is.
    Imported,
    /// The user set it.
    Manual,
}

/// The bar structure of a beat grid.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BarInfo {
    /// Beats in a bar (`2..=12`, normally 4).
    pub beats_per_bar: u8,
    /// Beat numbers `n` with `n mod beats_per_bar == offset` are beat 1 of a bar.
    pub offset: u8,
    /// Where this came from.
    pub source: BarSource,
    /// How sure the analysis was, `0.0..=1.0` (1 for imported and manual values).
    pub confidence: f32,
    /// Length in bars of the phrase the analysis found (0 = no phrase evidence).
    pub phrase_bars: u8,
    /// Bars with `bar_number mod phrase_bars == phrase_offset` start a phrase.
    pub phrase_offset: u8,
}

impl Default for BarInfo {
    fn default() -> Self {
        BarInfo {
            beats_per_bar: 4,
            offset: 0,
            source: BarSource::Guessed,
            confidence: 0.0,
            phrase_bars: 0,
            phrase_offset: 0,
        }
    }
}

impl BarInfo {
    /// Clamp every field into its valid range (stored and imported values are hostile input).
    pub fn sanitised(mut self) -> BarInfo {
        self.beats_per_bar = self.beats_per_bar.clamp(MIN_BEATS_PER_BAR, MAX_BEATS_PER_BAR);
        self.offset %= self.beats_per_bar;
        self.confidence = if self.confidence.is_finite() { self.confidence.clamp(0.0, 1.0) } else { 0.0 };
        if !PHRASE_LENGTHS.contains(&self.phrase_bars) {
            self.phrase_bars = 0;
        }
        self.phrase_offset = if self.phrase_bars == 0 { 0 } else { self.phrase_offset % self.phrase_bars };
        self
    }

    /// The bar position is a guess (nothing detected, imported or set).
    pub fn is_guessed(&self) -> bool {
        self.source == BarSource::Guessed
    }

    /// A bar structure from an imported grid: the marker at the first beat is beat `beat_in_bar`
    /// (1-based) of a bar of `beats_per_bar` beats. `None` for nonsense values.
    pub fn imported(beat_in_bar: u32, beats_per_bar: u32) -> Option<BarInfo> {
        if !(u32::from(MIN_BEATS_PER_BAR)..=u32::from(MAX_BEATS_PER_BAR)).contains(&beats_per_bar)
            || beat_in_bar == 0
            || beat_in_bar > beats_per_bar
        {
            return None;
        }
        // Beat 0 of the grid is beat `beat_in_bar`, so beat number n is a downbeat when
        // n + beat_in_bar - 1 is a multiple of the bar length.
        let offset = (beats_per_bar - (beat_in_bar - 1)) % beats_per_bar;
        Some(BarInfo {
            beats_per_bar: beats_per_bar as u8,
            offset: offset as u8,
            source: BarSource::Imported,
            confidence: 1.0,
            phrase_bars: 0,
            phrase_offset: 0,
        })
    }
}

impl TempoMap {
    /// The bar structure.
    pub fn bars(&self) -> &BarInfo {
        &self.bars
    }

    /// This map with another bar structure (sanitised).
    pub fn with_bars(mut self, bars: BarInfo) -> TempoMap {
        self.bars = bars.sanitised();
        self
    }

    /// Beats in a bar.
    #[inline]
    pub fn beats_per_bar(&self) -> u32 {
        u32::from(self.bars.beats_per_bar.max(1))
    }

    /// The beat number that is beat 1 of a bar, reduced to `0..beats_per_bar`.
    #[inline]
    pub fn bar_offset(&self) -> i64 {
        i64::from(self.bars.offset)
    }

    /// Position within the bar of beat position `beat`: `0.0` is beat 1, `3.5` the "and" of
    /// beat 4 (in 4/4).
    #[inline]
    pub fn beat_in_bar(&self, beat: f64) -> f64 {
        (beat - self.bar_offset() as f64).rem_euclid(f64::from(self.beats_per_bar()))
    }

    /// Whether beat number `n` is beat 1 of a bar.
    #[inline]
    pub fn is_downbeat(&self, n: i64) -> bool {
        (n - self.bar_offset()).rem_euclid(i64::from(self.beats_per_bar())) == 0
    }

    /// Phase within the bar at `t`, in `0.0..1.0`.
    pub fn bar_phase_at(&self, t: f64) -> f64 {
        self.beat_in_bar(self.beat_at(t)) / f64::from(self.beats_per_bar())
    }

    /// Beat position of the bar line at or before beat position `beat`.
    #[inline]
    pub fn bar_start_at_or_before(&self, beat: f64) -> f64 {
        let n = f64::from(self.beats_per_bar());
        let off = self.bar_offset() as f64;
        off + n * ((beat - off) / n + 1e-9).floor()
    }

    /// Beat position of the start of the `bars`-bar phrase at or before `beat`. Phrases follow
    /// the analysis's phrase phase when it found one for this length (or a multiple of it), and
    /// count from the first bar line otherwise.
    pub fn phrase_start_at_or_before(&self, beat: f64, bars: u32) -> f64 {
        let n = f64::from(self.beats_per_bar());
        let bars = f64::from(bars.max(1));
        let off = self.bar_offset() as f64;
        let bar = ((beat - off) / n + 1e-9).floor();
        let phase = match self.bars.phrase_bars {
            0 => 0.0,
            p => f64::from(self.bars.phrase_offset % p) % bars,
        };
        off + n * (phase + bars * ((bar - phase) / bars + 1e-9).floor())
    }

    /// Time of the first bar line at or after the start of the track.
    pub fn first_downbeat_secs(&self) -> f64 {
        let n = f64::from(self.beats_per_bar());
        let off = self.bar_offset() as f64;
        self.secs_of_beat(off + n * ((self.beat_at(0.0) - off) / n - 1e-9).ceil())
    }

    /// Time of the bar line nearest `t`.
    pub fn nearest_downbeat_secs(&self, t: f64) -> f64 {
        let n = f64::from(self.beats_per_bar());
        let off = self.bar_offset() as f64;
        self.secs_of_beat(off + n * ((self.beat_at(t) - off) / n).round())
    }

    /// Time of the first bar line strictly after `t`.
    pub fn next_downbeat_secs(&self, t: f64) -> f64 {
        let start = self.bar_start_at_or_before(self.beat_at(t));
        self.secs_of_beat(start + f64::from(self.beats_per_bar()))
    }

    /// Time of the bar line at or before `t`.
    pub fn bar_start_secs_at_or_before(&self, t: f64) -> f64 {
        self.secs_of_beat(self.bar_start_at_or_before(self.beat_at(t)))
    }

    /// The playhead's nearest beat becomes beat 1 of a bar (the user says "this is the one").
    pub fn with_downbeat_at(&self, t: f64) -> Option<TempoMap> {
        if !t.is_finite() {
            return None;
        }
        let n = self.beat_at(t).round() as i64;
        let bars = BarInfo {
            offset: n.rem_euclid(i64::from(self.beats_per_bar())) as u8,
            source: BarSource::Manual,
            confidence: 1.0,
            phrase_bars: 0,
            phrase_offset: 0,
            ..self.bars
        };
        let out = self.clone().with_bars(bars);
        (out != *self).then_some(out)
    }

    /// The bar lines move `delta` beats later (negative: earlier); the beats stay where they are.
    pub fn with_bar_shifted(&self, delta: i32) -> Option<TempoMap> {
        let n = i64::from(self.beats_per_bar());
        let offset = (self.bar_offset() + i64::from(delta)).rem_euclid(n) as u8;
        if delta == 0 || n == 1 {
            return None;
        }
        let bars = BarInfo {
            offset,
            source: BarSource::Manual,
            confidence: 1.0,
            phrase_bars: 0,
            phrase_offset: 0,
            ..self.bars
        };
        Some(self.clone().with_bars(bars))
    }

    /// A bar of `n` beats (`2..=12`); the first bar line stays where it is. `None` when `n` is
    /// out of range or unchanged.
    pub fn with_beats_per_bar(&self, n: u32) -> Option<TempoMap> {
        if !(u32::from(MIN_BEATS_PER_BAR)..=u32::from(MAX_BEATS_PER_BAR)).contains(&n)
            || n == self.beats_per_bar()
        {
            return None;
        }
        let bars = BarInfo {
            beats_per_bar: n as u8,
            source: BarSource::Manual,
            confidence: 1.0,
            phrase_bars: 0,
            phrase_offset: 0,
            ..self.bars
        };
        Some(self.clone().with_bars(bars))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(offset: u8) -> TempoMap {
        TempoMap::constant(120.0, 1.0).unwrap().with_bars(BarInfo { offset, ..Default::default() })
    }

    #[test]
    fn default_reads_as_first_beat_guessed() {
        let m = TempoMap::constant(120.0, 1.0).unwrap();
        assert!(m.bars().is_guessed());
        assert!(m.is_downbeat(0) && m.is_downbeat(4) && !m.is_downbeat(1));
        assert!((m.bar_phase_at(1.0)).abs() < 1e-9);
        // An old map without bar fields reads as guessed.
        let m: TempoMap =
            serde_json::from_str(r#"{"anchors":[{"secs":0.5,"beat":0.0,"bpm":120.0}]}"#).unwrap();
        assert_eq!(*m.bars(), BarInfo::default());
    }

    #[test]
    fn offset_moves_the_bar_lines_not_the_beats() {
        let m = map(1); // beat 1 is the grid's beat number 1 (secs 1.5)
        assert!(m.is_downbeat(1) && m.is_downbeat(-3) && !m.is_downbeat(0));
        assert!((m.nearest_downbeat_secs(1.6) - 1.5).abs() < 1e-9);
        assert!((m.next_downbeat_secs(1.5) - 3.5).abs() < 1e-9);
        assert!((m.bar_start_secs_at_or_before(3.4) - 1.5).abs() < 1e-9);
        assert!((m.beat_in_bar(m.beat_at(1.5))).abs() < 1e-9);
        assert!((m.first_downbeat_secs() - 1.5).abs() < 1e-9, "beat number -3 is before the track");
        assert!((map(0).first_downbeat_secs() - 1.0).abs() < 1e-9);
        assert!((m.beat_in_bar(m.beat_at(1.0)) - 3.0).abs() < 1e-9, "the beat before beat 1 is beat 4");
    }

    #[test]
    fn edits_set_shift_and_resize() {
        let m = TempoMap::constant(120.0, 1.0).unwrap();
        // Playhead near beat number 2 (secs 2.0): it becomes beat 1.
        let d = m.with_downbeat_at(2.05).unwrap();
        assert!(d.is_downbeat(2) && !d.is_downbeat(0));
        assert_eq!(d.bars().source, BarSource::Manual);
        assert!(d.with_downbeat_at(2.0).is_none(), "already the downbeat");
        // Shifting by one beat later moves beat 1 from number 2 to number 3; left wraps around.
        let s = d.with_bar_shifted(1).unwrap();
        assert!(s.is_downbeat(3) && !s.is_downbeat(2));
        assert!(d.with_bar_shifted(-3).unwrap().is_downbeat(3));
        assert!(d.with_bar_shifted(0).is_none());
        let w = d.with_beats_per_bar(3).unwrap();
        assert_eq!(w.beats_per_bar(), 3);
        assert!(w.is_downbeat(2) && w.is_downbeat(5));
        assert!(d.with_beats_per_bar(4).is_none() && d.with_beats_per_bar(1).is_none());
        assert!(d.with_beats_per_bar(13).is_none());
    }

    #[test]
    fn bar_info_survives_edits_and_serialisation() {
        let m = TempoMap::new(&[(0.0, 0.0), (4.0, 8.0)], 100.0).unwrap().with_bars(BarInfo {
            offset: 2,
            source: BarSource::Detected,
            confidence: 0.9,
            ..Default::default()
        });
        for e in [
            m.shifted(0.01).unwrap(),
            m.with_bpm_adjusted(6.0, 1.0).unwrap(),
            m.with_anchor_added(2.04).unwrap(),
            m.with_anchor_moved(1, 4.01).unwrap(),
            m.with_anchor_removed(1).unwrap(),
            m.with_first_beat_at(0.3).unwrap(),
        ] {
            assert_eq!(e.bars().source, BarSource::Detected);
            assert_eq!(e.bars().beats_per_bar, 4);
        }
        // Scaling the tempo invalidates the bar position: it is a guess again.
        assert!(m.scaled(2.0).unwrap().bars().is_guessed());
        let back: TempoMap = serde_json::from_str(&serde_json::to_string(&m).unwrap()).unwrap();
        assert_eq!(back, m);
        // Hostile stored values are clamped.
        let bad = r#"{"anchors":[{"secs":0.0,"beat":0.0,"bpm":120.0}],"bars":{"beats_per_bar":200,"offset":250,"confidence":9.0,"phrase_bars":7}}"#;
        let b: TempoMap = serde_json::from_str(bad).unwrap();
        assert!(b.bars().beats_per_bar <= MAX_BEATS_PER_BAR && b.bars().offset < b.bars().beats_per_bar);
        assert!(b.bars().confidence <= 1.0 && b.bars().phrase_bars == 0);
    }

    #[test]
    fn first_beat_here_renumbers_a_known_downbeat() {
        // Beat 1 is beat number 2 (secs 2.0). Moving the first beat to the old beat 1 (secs 1.5
        // is not a beat of the new grid) keeps the same physical downbeats.
        let m = map(2).with_bars(BarInfo { offset: 2, source: BarSource::Manual, ..Default::default() });
        let n = m.with_first_beat_at(2.0 + 0.5).unwrap(); // beat 0 now at 2.5 = old beat number 3
        assert!(n.is_downbeat(-1), "old downbeat at 2.0 is the new beat -1");
    }

    #[test]
    fn imported_marker_beat_maps_to_an_offset() {
        let b = BarInfo::imported(1, 4).unwrap();
        assert_eq!((b.offset, b.source), (0, BarSource::Imported));
        // The marker is beat 3 of its bar: beat number 2 is the next beat 1.
        let b = BarInfo::imported(3, 4).unwrap();
        assert_eq!(b.offset, 2);
        assert!(BarInfo::imported(0, 4).is_none() && BarInfo::imported(5, 4).is_none());
        assert!(BarInfo::imported(1, 1).is_none());
    }

    #[test]
    fn phrases_count_from_the_found_phase() {
        let mut b = BarInfo { offset: 1, phrase_bars: 8, phrase_offset: 3, ..Default::default() };
        b.source = BarSource::Detected;
        let m = TempoMap::constant(120.0, 0.0).unwrap().with_bars(b);
        // bar 3 starts at beat 1 + 4*3 = 13; the next 8-bar phrase starts at bar 11 (beat 45).
        assert_eq!(m.phrase_start_at_or_before(20.0, 8), 13.0);
        assert_eq!(m.phrase_start_at_or_before(45.0, 8), 45.0);
        assert_eq!(m.phrase_start_at_or_before(44.9, 8), 13.0);
        // A 4-bar phrase inside an 8-bar one starts every 4 bars from the same phase.
        assert_eq!(m.phrase_start_at_or_before(30.0, 4), 29.0);
        assert_eq!(m.phrase_start_at_or_before(7.0, 1), 5.0);
    }
}
