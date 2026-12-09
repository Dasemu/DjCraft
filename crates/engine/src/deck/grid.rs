//! The deck's beat grid: a tempo map (constant or variable) and lookups on it.
//!
//! The map is an immutable `Arc<TempoMap>`; editing it means building a new map off the audio
//! thread and handing it over with `Command::SetGrid` (the old one leaves through the engine's
//! grid garbage queue). Lookups convert frames to seconds and keep the index of the segment last
//! used in `grid_seg`, so following the playhead costs a comparison or two, never a search per
//! call, and nothing allocates or locks.

use super::Deck;
use djcraft_analysis::TempoMap;
use std::sync::Arc;

impl Deck {
    /// Current beat grid (the track's, or an edited one).
    pub fn grid(&self) -> Option<&Arc<TempoMap>> {
        self.grid.as_ref()
    }

    /// Replace the beat grid; returns the previous one so the caller can drop it off the audio
    /// thread.
    pub fn set_grid(&mut self, grid: Option<Arc<TempoMap>>) -> Option<Arc<TempoMap>> {
        let old = std::mem::replace(&mut self.grid, grid);
        self.grid_seg.set(0);
        self.update_slicer();
        old
    }

    /// Take the grid out (before a load or eject, so the caller drops it off the audio thread).
    pub fn take_grid(&mut self) -> Option<Arc<TempoMap>> {
        self.grid_seg.set(0);
        self.grid.take()
    }

    #[inline]
    fn frame_secs(&self, frame: f64) -> f64 {
        frame / self.sample_rate as f64
    }

    /// Beat position at `frame`, `None` without a grid.
    #[inline]
    pub(super) fn beat_at_frame(&self, frame: f64) -> Option<f64> {
        let g = self.grid.as_deref()?;
        let mut seg = self.grid_seg.get();
        let b = g.beat_at_hinted(self.frame_secs(frame), &mut seg);
        self.grid_seg.set(seg);
        Some(b)
    }

    /// Frame of beat position `beat`, `None` without a grid.
    #[inline]
    pub(super) fn frame_of_beat(&self, beat: f64) -> Option<f64> {
        let g = self.grid.as_deref()?;
        let mut seg = self.grid_seg.get();
        let t = g.secs_of_beat_hinted(beat, &mut seg);
        self.grid_seg.set(seg);
        Some(t * self.sample_rate as f64)
    }

    /// The frame `beats` beats after `frame` along the grid (`None` without a grid).
    #[inline]
    pub(crate) fn frame_plus_beats(&self, frame: f64, beats: f64) -> Option<f64> {
        let b = self.beat_at_frame(frame)?;
        self.frame_of_beat(b + beats)
    }

    /// Tempo of the grid at the playhead (BPM; 0 without a grid). This is the track's own tempo
    /// there, before the tempo slider.
    #[inline]
    pub fn local_bpm(&self) -> f64 {
        let Some(g) = self.grid.as_deref() else {
            return 0.0;
        };
        let mut seg = self.grid_seg.get();
        let bpm = g.bpm_at_hinted(self.frame_secs(self.position), &mut seg);
        self.grid_seg.set(seg);
        bpm
    }

    /// Beats in a bar of the grid (4 without a grid).
    #[inline]
    pub fn beats_per_bar(&self) -> u32 {
        self.grid.as_deref().map(|g| g.beats_per_bar()).unwrap_or(4)
    }

    /// Phase within the bar at beat position `beat` (0 without a grid): beat 1 of the bar is 0.
    #[inline]
    pub(super) fn bar_phase_of_beat(&self, beat: f64) -> f64 {
        match self.grid.as_deref() {
            Some(g) => g.beat_in_bar(beat) / f64::from(g.beats_per_bar()),
            None => 0.0,
        }
    }

    /// Beat position of the bar line at or before `beat` (`beat` itself without a grid).
    #[inline]
    pub(super) fn bar_start_beat(&self, beat: f64) -> f64 {
        self.grid.as_deref().map(|g| g.bar_start_at_or_before(beat)).unwrap_or(beat)
    }

    /// The beat number that is beat 1 of a bar, reduced to `0..beats_per_bar` (0 without a grid):
    /// the origin bars are counted from.
    #[inline]
    pub(super) fn bar_origin(&self) -> f64 {
        self.grid.as_deref().map(|g| g.bar_offset() as f64).unwrap_or(0.0)
    }

    /// Whether `beats` is a whole number of bars (at least one) of a grid whose bar lines are
    /// known (detected, imported or set); with a guessed bar position loops and jumps keep
    /// snapping to beats only.
    #[inline]
    pub(super) fn is_whole_bars(&self, beats: f64) -> bool {
        let n = f64::from(self.beats_per_bar());
        self.grid.as_deref().is_some_and(|g| !g.bars().is_guessed())
            && beats.abs() >= n - 1e-9
            && ((beats.abs() / n) - (beats.abs() / n).round()).abs() < 1e-9
    }

    /// Phase within the beat at `frame` (0 without a grid).
    #[inline]
    pub(super) fn phase_at_frame(&self, frame: f64) -> f64 {
        self.beat_at_frame(frame).map(|b| b.rem_euclid(1.0)).unwrap_or(0.0)
    }

    /// Pitch bend multiplier (1 = none).
    pub fn bend(&self) -> f64 {
        self.bend
    }

    /// Beat-phase offset the sync phase lock holds (beats).
    pub(crate) fn sync_offset(&self) -> f64 {
        self.sync_offset
    }

    /// Set the beat-phase offset the sync phase lock holds.
    pub(crate) fn set_sync_offset(&mut self, beats: f64) {
        self.sync_offset = if beats.is_finite() { beats.clamp(-0.5, 0.5) } else { 0.0 };
    }

    /// Frame of the grid's first anchor (NaN without a grid).
    pub(super) fn grid_anchor_frame(&self) -> f64 {
        self.grid.as_deref().map(|g| g.first_anchor_secs() * self.sample_rate as f64).unwrap_or(f64::NAN)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::track::Track;

    const SR: u32 = 48_000;

    /// 120 BPM for 8 beats from 0 s, then 96 BPM (beats 0.625 s apart).
    fn variable_track(secs: f64) -> Arc<Track> {
        let mut t = Track::silent((secs * SR as f64) as usize, SR);
        t.beatgrid = TempoMap::new(&[(0.0, 0.0), (4.0, 8.0)], 96.0).map(Arc::new);
        Arc::new(t)
    }

    fn run(d: &mut Deck, blocks: usize) {
        let mut out = vec![0.0; 480 * 2];
        for _ in 0..blocks {
            d.process(&mut out);
        }
    }

    #[test]
    fn local_tempo_follows_the_playhead() {
        let mut d = Deck::new(SR, 480);
        d.load(variable_track(20.0));
        d.play();
        run(&mut d, 100); // 1 s
        assert!((d.effective_bpm() - 120.0).abs() < 1e-9);
        d.set_tempo(1.1);
        run(&mut d, 400); // well past the change at 4 s
        assert!((d.local_bpm() - 96.0).abs() < 1e-9);
        assert!((d.effective_bpm() - 96.0 * 1.1).abs() < 1e-9);
    }

    #[test]
    fn loops_and_jumps_span_real_beats() {
        let mut d = Deck::new(SR, 480);
        d.load(variable_track(30.0));
        // 4-beat loop that crosses the tempo change: beats 6..10 = 3 s .. 4 s + 2 × 0.625 s.
        d.seek(3.0 * SR as f64);
        d.auto_loop(4.0);
        let ls = d.loop_state();
        assert!((ls.start - 3.0 * SR as f64).abs() < 1.0);
        assert!((ls.end - 5.25 * SR as f64).abs() < 1.0, "end {}", ls.end / SR as f64);
        d.exit_loop();
        // Beat jump of 4 from beat 8 (4 s) lands on beat 12 (6.5 s), not 4 × 0.5 s later.
        d.seek(4.0 * SR as f64);
        d.beat_jump(4);
        assert!((d.position() - 6.5 * SR as f64).abs() < 1.0, "pos {}", d.position() / SR as f64);
        d.beat_jump(-6); // back to beat 6 at 3 s
        assert!((d.position() - 3.0 * SR as f64).abs() < 1.0);
        // Quantised cue snaps to the real beat in the slower part: 7.4 s is nearest beat 13 (7.125 s)
        // is 0.275 s away, beat 14 (7.75 s) 0.35 s.
        d.seek(7.4 * SR as f64);
        d.set_cue_here();
        assert!((d.cue() - 7.125 * SR as f64).abs() < 1.0, "cue {}", d.cue() / SR as f64);
    }

    /// 120 BPM, beat 0 at 0 s; the bar lines are on beat numbers 1, 5, 9 (offset 1) at 4 or 3
    /// beats to the bar.
    fn barred_deck(beats_per_bar: u8, offset: u8) -> Deck {
        use djcraft_analysis::{BarInfo, BarSource};
        let mut t = Track::silent(60 * SR as usize, SR);
        t.beatgrid = TempoMap::constant(120.0, 0.0).map(|m| {
            Arc::new(m.with_bars(BarInfo {
                beats_per_bar,
                offset,
                source: BarSource::Detected,
                ..Default::default()
            }))
        });
        let mut d = Deck::new(SR, 480);
        d.load(Arc::new(t));
        d
    }

    const BEAT: f64 = 24_000.0;

    #[test]
    fn bar_phase_and_published_metre_follow_the_grid_bars() {
        let mut d = barred_deck(3, 1);
        d.seek(1.0 * BEAT); // beat number 1 is beat 1 of a bar
        assert!(d.bar_phase() < 1e-9);
        d.seek(2.0 * BEAT);
        assert!((d.bar_phase() - 1.0 / 3.0).abs() < 1e-9);
        d.seek(0.0);
        assert!((d.bar_phase() - 2.0 / 3.0).abs() < 1e-9, "the beat before beat 1 is the last of the bar");
        let st = crate::state::DeckState::new();
        d.publish(&st);
        assert_eq!(st.beats_per_bar.load(std::sync::atomic::Ordering::Relaxed), 3);
    }

    #[test]
    fn whole_bar_loops_start_on_a_bar_line_when_quantised() {
        let mut d = barred_deck(4, 1);
        d.seek(7.3 * BEAT); // beat 3 of the bar that starts on beat number 5
        d.auto_loop(4.0);
        let ls = d.loop_state();
        assert!((ls.start - 5.0 * BEAT).abs() < 1.0, "start {}", ls.start / BEAT);
        assert!((ls.end - 9.0 * BEAT).abs() < 1.0);
        d.exit_loop();
        // Two beats are not whole bars: they start on the beat.
        d.auto_loop(2.0);
        assert!((d.loop_state().start - 7.0 * BEAT).abs() < 1.0);
        d.exit_loop();
        // Quantise off: the loop starts where the playhead is.
        d.set_quantize(false);
        d.seek(7.3 * BEAT);
        d.auto_loop(4.0);
        assert!((d.loop_state().start - 7.3 * BEAT).abs() < 1.0);
    }

    #[test]
    fn bar_jumps_land_on_bar_lines_when_stopped_and_keep_the_place_when_playing() {
        let mut d = barred_deck(4, 1);
        d.seek(7.3 * BEAT);
        d.beat_jump(8);
        // 15.3 is nearest the bar line on beat 17.
        assert!((d.position() - 17.0 * BEAT).abs() < 1.0, "stopped: {}", d.position() / BEAT);
        d.beat_jump(-4);
        assert!((d.position() - 13.0 * BEAT).abs() < 1.0);
        // Not a whole number of bars: the same beat count as always.
        d.seek(7.3 * BEAT);
        d.beat_jump(2);
        assert!((d.position() - 9.3 * BEAT).abs() < 1.0);
        // Playing: the place in the bar is kept.
        d.seek(7.3 * BEAT);
        d.play();
        d.beat_jump(4);
        assert!((d.position() - 11.3 * BEAT).abs() < 1.0);
    }

    #[test]
    fn a_guessed_bar_position_keeps_beat_snapping() {
        let mut d = Deck::new(SR, 480);
        let mut t = Track::silent(60 * SR as usize, SR);
        t.beatgrid = TempoMap::constant(120.0, 0.0).map(Arc::new); // bars guessed
        d.load(Arc::new(t));
        d.seek(7.3 * BEAT);
        d.auto_loop(4.0);
        assert!(
            (d.loop_state().start - 7.0 * BEAT).abs() < 1.0,
            "the loop starts on the beat, not a guessed bar"
        );
        d.exit_loop();
        d.seek(7.3 * BEAT);
        d.beat_jump(8);
        assert!((d.position() - 15.3 * BEAT).abs() < 1.0);
    }

    #[test]
    fn slicer_windows_start_on_bar_lines() {
        let mut d = barred_deck(4, 1);
        d.seek(6.5 * BEAT); // bars start on 1, 5, 9, 13: the 8-beat window is [1, 9)
        d.update_slicer();
        assert_eq!(d.slicer_window(), 1.0);
        assert_eq!(d.current_slice(), Some(5));
        d.seek(9.2 * BEAT);
        d.update_slicer();
        assert_eq!(d.slicer_window(), 9.0);
        assert_eq!(d.current_slice(), Some(0));
        // Waltz time: the window is three bars and slice 0 is beat 1 of a bar.
        let mut w = barred_deck(3, 2);
        w.seek(3.5 * BEAT); // bar lines on 2, 5, 8, 11
        w.update_slicer();
        assert_eq!((w.slicer_window(), w.current_slice()), (2.0, Some(1)));
        w.seek(11.2 * BEAT);
        w.update_slicer();
        assert_eq!((w.slicer_window(), w.current_slice()), (11.0, Some(0)));
    }

    #[test]
    fn grid_swap_returns_the_old_map() {
        let mut d = Deck::new(SR, 480);
        d.load(variable_track(10.0));
        let edited = TempoMap::constant(100.0, 0.0).map(Arc::new);
        let old = d.set_grid(edited);
        assert!(old.is_some_and(|g| g.is_variable()));
        assert!((d.local_bpm() - 100.0).abs() < 1e-9);
        assert!(d.take_grid().is_some());
        assert_eq!(d.local_bpm(), 0.0);
    }
}
