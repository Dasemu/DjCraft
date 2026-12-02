//! Deck performance features: saved loop recall, loop roll, slicer and key cue. (Beat grid
//! edits build a new tempo map off the audio thread; see `grid.rs`.)
//!
//! Everything here is plain arithmetic on deck fields, so it is safe to call from
//! the audio thread.

use super::{Deck, LoopState, MIN_LOOP_FRAMES};
use crate::state::{DeckState, NO_SLICE};
use crate::track::NUM_HOT_CUES;
use std::sync::atomic::Ordering;

/// Loop roll length in beats for each of the 8 pads.
pub const LOOP_ROLL_BEATS: [f64; 8] = [1.0 / 16.0, 0.125, 0.25, 0.5, 1.0, 2.0, 4.0, 8.0];

/// Key shift of the key cue mode in semitones for each of the 8 pads.
pub const KEY_CUE_SEMITONES: [f32; 8] = [-4.0, -3.0, -2.0, -1.0, 0.0, 1.0, 2.0, 3.0];

/// Number of slices in the slicer window (one beat each).
pub const SLICER_SLICES: usize = 8;

/// Per-deck state of the performance pads.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct PerfState {
    /// A loop roll is held.
    roll_active: bool,
    /// The deck's loop before the roll started (restored on release).
    roll_prev_loop: LoopState,
    /// Key shift of the key cue mode overriding the deck's own (semitones).
    key_cue: Option<f32>,
    /// First beat (grid index) of the current 8-beat slicer window.
    slicer_window: f64,
    /// Slice under the playhead.
    slice: Option<usize>,
}

impl Deck {
    // ------------------------------------------------------------------
    // Effective flags (deck setting combined with performance overrides)
    // ------------------------------------------------------------------

    /// Whether the hidden slip playhead runs (slip toggle or a held loop roll).
    #[inline]
    pub(super) fn slipping(&self) -> bool {
        self.slip || self.perf.roll_active
    }

    /// Key lock, forced on during key cue.
    #[inline]
    pub(super) fn effective_keylock(&self) -> bool {
        self.keylock || self.perf.key_cue.is_some()
    }

    /// Key shift in semitones, overridden during key cue.
    #[inline]
    pub(super) fn effective_semitones(&self) -> f32 {
        self.perf.key_cue.unwrap_or(self.pitch_semitones)
    }

    /// Whether a loop roll is held.
    pub fn loop_roll_active(&self) -> bool {
        self.perf.roll_active
    }

    /// Key shift of the key cue mode, if key cue is overriding the deck key shift.
    pub fn key_cue_shift(&self) -> Option<f32> {
        self.perf.key_cue
    }

    /// Slicer: slice (0..8) of the current 8-beat window under the playhead.
    pub fn current_slice(&self) -> Option<usize> {
        self.perf.slice
    }

    /// Slicer: first beat index of the current 8-beat window.
    pub fn slicer_window(&self) -> f64 {
        self.perf.slicer_window
    }

    // ------------------------------------------------------------------
    // Saved loops
    // ------------------------------------------------------------------

    /// Recall a saved loop. If it is already the active loop, exit it instead.
    pub fn recall_loop(&mut self, start: f64, end: f64) {
        if self.track.is_none() || !start.is_finite() || !end.is_finite() {
            return;
        }
        let start = start.max(0.0);
        let end = end.min(self.frames());
        if end - start < MIN_LOOP_FRAMES {
            return;
        }
        let ls = self.loop_state;
        if ls.active && (ls.start - start).abs() < 1.0 && (ls.end - end).abs() < 1.0 {
            self.exit_loop();
            return;
        }
        let inside = self.position >= start && self.position < end;
        self.loop_state = LoopState { active: true, start, end, pending_in: false };
        if !inside {
            let target = self.phase_preserving_target(start);
            let target = if target >= start && target < end { target } else { start };
            self.seek(target);
        }
    }

    // ------------------------------------------------------------------
    // Loop roll
    // ------------------------------------------------------------------

    /// Start (or resize) a loop roll of `beats` beats. The hidden playhead keeps
    /// running regardless of the slip toggle; [`Deck::loop_roll_release`] returns to it.
    pub fn loop_roll(&mut self, beats: f64) {
        if self.grid.is_none() || self.track.is_none() || !self.playing || beats <= 0.0 {
            return;
        }
        let reference = if self.perf.roll_active {
            // Re-sync to where playback would be when switching roll size.
            self.slip_position
        } else {
            self.perf.roll_prev_loop = self.loop_state;
            self.perf.roll_active = true;
            if !self.slip {
                self.slip_position = self.position;
            }
            self.position
        };
        // `beats` real beats of the grid from the (quantised) start.
        let Some(b) = self.beat_at_frame(reference) else {
            return;
        };
        let start_beat = if self.quantize { (b / beats).floor() * beats } else { b };
        let (Some(start), Some(end)) =
            (self.frame_of_beat(start_beat), self.frame_of_beat(start_beat + beats))
        else {
            return;
        };
        let start = if self.quantize { start.max(0.0) } else { reference };
        let end = (start + (end - start).max(MIN_LOOP_FRAMES)).min(self.frames());
        if end - start < MIN_LOOP_FRAMES {
            return;
        }
        self.loop_state = LoopState { active: true, start, end, pending_in: false };
        self.position = start + (reference - start).rem_euclid(end - start);
        self.wsola.reset(self.position);
    }

    /// Release the loop roll: restore the previous loop and resume where playback
    /// would have been.
    pub fn loop_roll_release(&mut self) {
        if !self.perf.roll_active {
            return;
        }
        self.perf.roll_active = false;
        self.loop_state = self.perf.roll_prev_loop;
        let max = (self.frames() - 1.0).max(0.0);
        self.position = self.slip_position.clamp(0.0, max);
        // If the previous loop was active, continue inside it at the phase it
        // would have had.
        let ls = self.loop_state;
        if ls.active && ls.len() >= MIN_LOOP_FRAMES && (self.position < ls.start || self.position >= ls.end) {
            self.position = ls.start + (self.position - ls.start).rem_euclid(ls.len());
        }
        if !self.slip {
            self.slip_position = self.position;
        }
        self.wsola.reset(self.position);
        self.update_slicer();
    }

    // ------------------------------------------------------------------
    // Slicer
    // ------------------------------------------------------------------

    /// Recompute the slicer window/slice from the playhead. The window is the
    /// grid-aligned 8-beat block that contains the playhead; it only moves when the
    /// playhead leaves it.
    pub(super) fn update_slicer(&mut self) {
        let Some(b) = self.beat_at_frame(self.position) else {
            self.perf.slice = None;
            return;
        };
        let n = SLICER_SLICES as f64;
        let w = self.perf.slicer_window;
        if self.perf.slice.is_none() || b < w || b >= w + n {
            self.perf.slicer_window = self.slicer_window_start(b, n);
        }
        let idx = (b - self.perf.slicer_window).floor().clamp(0.0, n - 1.0);
        self.perf.slice = Some(idx as usize);
    }

    /// First beat of the slicer window that holds beat position `b`: the window is a whole number
    /// of bars (two in 4/4), counted from the grid's bar lines, so slice 1 is always beat 1 of a
    /// bar.
    fn slicer_window_start(&self, b: f64, slices: f64) -> f64 {
        let per = f64::from(self.beats_per_bar());
        let bars = (slices / per).ceil().max(1.0);
        let off = self.bar_origin();
        let bar = ((b - off) / per).floor();
        off + per * bars * (bar / bars).floor()
    }

    /// Jump to slice `n` of the current window, keeping the phase within the slice.
    pub fn slice_jump(&mut self, n: usize) {
        if self.track.is_none() || n >= SLICER_SLICES {
            return;
        }
        self.update_slicer();
        let Some(b) = self.beat_at_frame(self.position) else {
            return;
        };
        let phase = b - b.floor();
        let Some(target) = self.frame_of_beat(self.perf.slicer_window + n as f64 + phase) else {
            return;
        };
        // Keep the playhead inside an active (normal) loop.
        let ls = self.loop_state;
        if ls.active && (target < ls.start || target >= ls.end) {
            self.exit_loop();
        }
        self.seek(target);
        self.update_slicer();
    }

    // ------------------------------------------------------------------
    // Key cue
    // ------------------------------------------------------------------

    /// Re-trigger hot cue `cue` with a temporary key shift of `semitones` (key lock
    /// forced on, so tempo is unchanged). Starts playback if paused.
    pub fn key_cue(&mut self, cue: usize, semitones: f32) {
        if self.track.is_none() || cue >= NUM_HOT_CUES {
            return;
        }
        let Some(frame) = self.hot_cues[cue] else {
            return;
        };
        self.perf.key_cue = Some(semitones.clamp(-12.0, 12.0));
        self.seek(frame);
        self.cue_preview = false;
        self.playing = true;
    }

    /// Leave key cue: the deck's own key shift and key lock apply again.
    pub fn key_cue_end(&mut self) {
        if self.perf.key_cue.take().is_some() {
            self.wsola.reset(self.position);
        }
    }

    // ------------------------------------------------------------------
    // State
    // ------------------------------------------------------------------

    pub(super) fn publish_perf(&self, st: &DeckState) {
        st.slice.store(self.perf.slice.map(|s| s as u32).unwrap_or(NO_SLICE), Ordering::Relaxed);
        st.loop_roll.store(self.perf.roll_active, Ordering::Relaxed);
        st.key_cue.store(self.perf.key_cue.is_some(), Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::track::Track;
    use std::sync::Arc;

    const SR: u32 = 48_000;
    const BEAT: f64 = 24_000.0; // 120 BPM at 48 kHz

    fn tone_track(secs: f64) -> Arc<Track> {
        let frames = (SR as f64 * secs) as usize;
        let mut t = Track::silent(frames, SR);
        for i in 0..frames {
            let s = (2.0 * std::f32::consts::PI * 440.0 * i as f32 / SR as f32).sin() * 0.5;
            t.samples[i * 2] = s;
            t.samples[i * 2 + 1] = s;
        }
        t.beatgrid = djcraft_analysis::TempoMap::constant(120.0, 0.0).map(Arc::new);
        Arc::new(t)
    }

    fn deck(secs: f64) -> Deck {
        let mut d = Deck::new(SR, 480);
        d.load(tone_track(secs));
        d
    }

    /// Render `n` blocks of 480 frames (10 ms each).
    fn run(d: &mut Deck, n: usize) {
        let mut out = vec![0.0; 480 * 2];
        for _ in 0..n {
            d.process(&mut out);
        }
    }

    fn zero_crossings(buf: &[f32]) -> usize {
        buf.as_chunks::<2>()
            .0
            .iter()
            .map(|f| f[0])
            .collect::<Vec<_>>()
            .windows(2)
            .filter(|w| (w[0] >= 0.0) != (w[1] >= 0.0))
            .count()
    }

    #[test]
    fn recall_loop_jumps_in_with_phase_and_toggles() {
        let mut d = deck(20.0);
        d.play();
        // Playhead at beat 10.25 (outside the loop [2, 4) beats).
        d.seek(10.25 * BEAT);
        d.recall_loop(2.0 * BEAT, 4.0 * BEAT);
        let ls = d.loop_state();
        assert!(ls.active);
        assert_eq!((ls.start, ls.end), (2.0 * BEAT, 4.0 * BEAT));
        // Quantised + playing: beat phase 0.25 is preserved.
        assert!((d.position() - 2.25 * BEAT).abs() < 1.0, "pos {}", d.position());
        run(&mut d, 200); // 2 s = 4 beats: stays inside the loop
        assert!(d.position() >= 2.0 * BEAT && d.position() < 4.0 * BEAT);
        // Recalling the active loop exits it.
        d.recall_loop(2.0 * BEAT, 4.0 * BEAT);
        assert!(!d.loop_state().active);
        // Inside the loop: no jump.
        d.seek(3.5 * BEAT);
        d.recall_loop(2.0 * BEAT, 4.0 * BEAT);
        assert_eq!(d.position(), 3.5 * BEAT);
        // Not quantised: jump to the loop start.
        d.exit_loop();
        d.set_quantize(false);
        d.seek(10.25 * BEAT);
        d.recall_loop(2.0 * BEAT, 4.0 * BEAT);
        assert_eq!(d.position(), 2.0 * BEAT);
        // Degenerate loops are ignored.
        d.exit_loop();
        d.recall_loop(5.0 * BEAT, 5.0 * BEAT + 10.0);
        assert!(!d.loop_state().active);
    }

    #[test]
    fn loop_roll_returns_to_hidden_playhead_without_slip() {
        let mut d = deck(20.0);
        assert!(!d.slip());
        d.play();
        run(&mut d, 105); // 1.05 s = beat 2.1
        let pressed_at = d.position();
        d.loop_roll(0.25); // 1/4 beat = 6000 frames, quantised to beat 2.0
        let ls = d.loop_state();
        assert!(ls.active && d.loop_roll_active());
        assert!((ls.start - 2.0 * BEAT).abs() < 1.0, "start {}", ls.start);
        assert!((ls.len() - 6_000.0).abs() < 1.0);
        // Pressing does not jump: the playhead is already inside the roll.
        assert!((d.position() - pressed_at).abs() < 1.0);
        run(&mut d, 100); // 1 s inside the roll
        assert!(d.position() >= ls.start && d.position() < ls.end);
        assert!((d.slip_position() - (pressed_at + 48_000.0)).abs() < 2.0);
        d.loop_roll_release();
        assert!(!d.loop_roll_active());
        assert!(!d.loop_state().active);
        assert!((d.position() - (pressed_at + 48_000.0)).abs() < 2.0, "pos {}", d.position());
        // Normal playback continues from there and the deck is not left slipping.
        run(&mut d, 10);
        assert!((d.position() - (pressed_at + 52_800.0)).abs() < 2.0);
        assert_eq!(d.slip_position(), d.position());
    }

    #[test]
    fn loop_roll_restores_previous_loop_and_resizes() {
        let mut d = deck(20.0);
        d.play();
        d.seek(8.0 * BEAT);
        d.auto_loop(4.0); // [8, 12) beats
        let prev = d.loop_state();
        run(&mut d, 50); // 0.5 s = beat 9.0
        d.loop_roll(1.0); // [9, 10)
        assert!((d.loop_state().start - 9.0 * BEAT).abs() < 1.0);
        d.loop_roll(0.5); // resize while held: [9.0, 9.5) from the hidden playhead
        assert!((d.loop_state().len() - 0.5 * BEAT).abs() < 1.0);
        run(&mut d, 150); // 1.5 s = 3 beats: hidden playhead at beat 12 -> wraps to 8
        d.loop_roll_release();
        assert_eq!(d.loop_state(), prev);
        assert!((d.position() - 8.0 * BEAT).abs() < 2.0, "pos {}", d.position());
        // Roll needs a playing deck.
        let mut p = deck(5.0);
        p.loop_roll(1.0);
        assert!(!p.loop_roll_active());
    }

    #[test]
    fn slicer_tracks_window_and_jumps_keep_phase() {
        let mut d = deck(20.0);
        d.seek(10.3 * BEAT); // window [8, 16), slice 2
        d.update_slicer();
        assert_eq!(d.slicer_window(), 8.0);
        assert_eq!(d.current_slice(), Some(2));
        d.play();
        d.slice_jump(6);
        assert!((d.position() - 14.3 * BEAT).abs() < 1.0, "pos {}", d.position());
        assert_eq!(d.current_slice(), Some(6));
        d.slice_jump(0);
        assert!((d.position() - 8.3 * BEAT).abs() < 1.0);
        // Playing across the window end moves the window.
        d.seek(15.9 * BEAT);
        run(&mut d, 10); // +0.2 beat
        assert_eq!(d.slicer_window(), 16.0);
        assert_eq!(d.current_slice(), Some(0));
        // Shared state reflects the slice.
        let st = DeckState::new();
        d.publish(&st);
        assert_eq!(st.slice.load(Ordering::Relaxed), 0);
        // Without a grid there is no slice.
        let mut e = Deck::new(SR, 480);
        e.update_slicer();
        assert_eq!(e.current_slice(), None);
        e.publish(&st);
        assert_eq!(st.slice.load(Ordering::Relaxed), NO_SLICE);
    }

    #[test]
    fn key_cue_shifts_key_and_restores() {
        let mut d = deck(10.0);
        d.set_pitch_semitones(1.0);
        d.set_hot_cue(3, 2.0 * BEAT);
        d.key_cue(3, 12.0);
        assert!(d.is_playing());
        assert_eq!(d.position(), 2.0 * BEAT);
        assert_eq!(d.key_cue_shift(), Some(12.0));
        let mut out = vec![0.0; 48_000 * 2];
        d.process(&mut out);
        d.process(&mut out);
        // An octave up at unchanged tempo: 880 Hz → ~1760 crossings/s.
        let zc = zero_crossings(&out);
        assert!((zc as i64 - 1760).abs() < 60, "zc {zc}");
        assert!((d.position() - (2.0 * BEAT + 96_000.0)).abs() < 3_000.0, "pos {}", d.position());
        // Leaving restores the deck's own key shift (+1, key lock off → vinyl pitch).
        d.key_cue_end();
        assert_eq!(d.key_cue_shift(), None);
        assert_eq!(d.pitch_semitones(), 1.0);
        assert!(!d.keylock());
        // Empty cue: nothing happens.
        d.key_cue(0, 2.0);
        assert_eq!(d.key_cue_shift(), None);
    }
}
