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
