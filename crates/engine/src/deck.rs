//! A playback deck: transport, tempo/key lock, cues, loops, slip, scratch, EQ,
//! filter and a 3-slot effect chain.

use crate::track::{LoopedSource, Track, NUM_HOT_CUES};
use djcraft_analysis::TempoMap;
use djcraft_dsp::effects::{FxContext, FxKind, FxSlot};
use djcraft_dsp::eq::ThreeBandEq;
use djcraft_dsp::filter::DjFilter;
use djcraft_dsp::interp::SampleSource;
use djcraft_dsp::meter::PeakMeter;
use djcraft_dsp::stretch::Wsola;
use djcraft_dsp::util::{db_to_lin, Smoother};
use std::cell::Cell;
use std::sync::Arc;

// ---- variable-tempo beat grids: tempo map lookups (see `grid.rs`) ----
mod grid;
mod perf;
// ---- per-stem effects: stem buses and routed FX slots (see `stemfx.rs`) ----
mod stemfx;
pub use perf::{KEY_CUE_SEMITONES, LOOP_ROLL_BEATS};

/// Loop region state.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LoopState {
    /// Loop is currently active.
    pub active: bool,
    /// Start frame.
    pub start: f64,
    /// End frame (exclusive).
    pub end: f64,
    /// Loop-in was pressed and we're waiting for loop-out.
    pub pending_in: bool,
}

impl Default for LoopState {
    fn default() -> Self {
        Self { active: false, start: 0.0, end: 0.0, pending_in: false }
    }
}

impl LoopState {
    /// Loop length in frames.
    #[inline]
    pub fn len(&self) -> f64 {
        (self.end - self.start).max(0.0)
    }
}

/// Number of effect slots per deck.
pub const DECK_FX_SLOTS: usize = 3;

/// Minimum loop length in frames.
const MIN_LOOP_FRAMES: f64 = 64.0;

/// A single deck.
pub struct Deck {
    sample_rate: u32,
    track: Option<Arc<Track>>,
    // ---- variable-tempo beat grids ----
    /// Beat grid (immutable; swapped whole, see `grid.rs`).
    grid: Option<Arc<TempoMap>>,
    /// Segment of `grid` used by the last lookup (follows the playhead).
    grid_seg: Cell<usize>,

    // transport
    playing: bool,
    position: f64,
    slip_position: f64,
    slip: bool,
    reverse: bool,
    ended: bool,
    cue_preview: bool,

    // rate
    tempo: f64,
    bend: f64,
    scratching: bool,
    scratch_velocity: f64,
    rate: f64, // smoothed effective rate
    keylock: bool,
    pitch_semitones: f32,
    wsola: Wsola,
    wsola_active: bool,

    // cues & loops
    cue: f64,
    hot_cues: [Option<f64>; NUM_HOT_CUES],
    loop_state: LoopState,
    quantize: bool,

    // processing
    trim_db: f32,
    gain: Smoother,
    eq: ThreeBandEq,
    filter: DjFilter,
    fx: Vec<FxSlot>,
    meter: PeakMeter,

    // mixer-related flags owned here for convenience
    pfl: bool,
    sync_master: bool,
    synced: bool,

    // ---- DVS: external rate source ----
    /// Speed ratio imposed by an external source (timecode); `None` = internal transport.
    ext_rate: Option<f64>,
    /// Multiply the external rate by tempo × bend ("software pitch").
    ext_follow_tempo: bool,
    // ---- variable-tempo beat grids: sync phase lock ----
    /// Small rate correction the engine applies to keep a synced deck on the master's beat
    /// (1 = none); not part of the displayed tempo.
    sync_nudge: f64,
    /// Beat-phase offset (beats) the phase lock holds against the master (0 after sync; a pitch
    /// bend moves it).
    sync_offset: f64,
    // performance pads (loop roll, slicer, key cue); see `perf.rs`
    perf: perf::PerfState,
    // ---- stems: per-stem gain/mute/solo, mixed into the source (see `stems.rs`) ----
    stem_mix: crate::stems::StemMix,
    // ---- per-stem effects (see `crate::stemfx`) ----
    stemfx: crate::stemfx::StemFx,
}

/// Per-sample rate smoothing while an external source drives the deck (≈1 ms).
const EXT_RATE_COEFF: f64 = 0.98;

impl Deck {
    /// Create an empty deck.
    pub fn new(sample_rate: u32, max_block_frames: usize) -> Self {
        Self {
            sample_rate,
            track: None,
            grid: None,
            grid_seg: Cell::new(0),
            playing: false,
            position: 0.0,
            slip_position: 0.0,
            slip: false,
            reverse: false,
            ended: false,
            cue_preview: false,
            tempo: 1.0,
            bend: 1.0,
            scratching: false,
            scratch_velocity: 0.0,
            rate: 0.0,
            keylock: false,
            pitch_semitones: 0.0,
            wsola: Wsola::for_sample_rate(sample_rate).with_lanes(4),
            wsola_active: false,
            cue: 0.0,
            hot_cues: [None; NUM_HOT_CUES],
            loop_state: LoopState::default(),
            quantize: true,
            trim_db: 0.0,
            gain: Smoother::new(1.0, 15.0, sample_rate as f32),
            eq: ThreeBandEq::new(sample_rate as f32),
            filter: DjFilter::new(sample_rate as f32),
            fx: (0..DECK_FX_SLOTS).map(|_| FxSlot::new(sample_rate as f32, max_block_frames)).collect(),
            meter: PeakMeter::default(),
            pfl: false,
            sync_master: false,
            synced: false,
            ext_rate: None,
            ext_follow_tempo: false,
            sync_nudge: 1.0,
            sync_offset: 0.0,
            perf: perf::PerfState::default(),
            stem_mix: crate::stems::StemMix::new(sample_rate),
            stemfx: crate::stemfx::StemFx::new(sample_rate, max_block_frames),
        }
    }

    // ------------------------------------------------------------------
    // Accessors
    // ------------------------------------------------------------------

    /// Loaded track.
    pub fn track(&self) -> Option<&Arc<Track>> {
        self.track.as_ref()
    }
    /// Whether playing.
    pub fn is_playing(&self) -> bool {
        self.playing
    }
    /// Audible position in frames.
    pub fn position(&self) -> f64 {
        self.position
    }
    /// Slip (hidden) position in frames.
    pub fn slip_position(&self) -> f64 {
        self.slip_position
    }
    /// Tempo slider ratio.
    pub fn tempo(&self) -> f64 {
        self.tempo
    }
    /// Effective BPM at the playhead (local grid tempo × tempo × bend), 0 if unknown.
    pub fn effective_bpm(&self) -> f64 {
        let speed = self.external_target().map(f64::abs).unwrap_or(self.tempo * self.bend);
        self.local_bpm() * speed
    }
    /// Phase within the beat 0..1 (0 if no grid).
    pub fn beat_phase(&self) -> f64 {
        self.phase_at_frame(self.position)
    }
    /// Phase within the bar 0..1.
    pub fn bar_phase(&self) -> f64 {
        self.beat_at_frame(self.position).map(|b| self.bar_phase_of_beat(b)).unwrap_or(0.0)
    }
    /// Loop state.
    pub fn loop_state(&self) -> LoopState {
        self.loop_state
    }
    /// Main cue frame.
    pub fn cue(&self) -> f64 {
        self.cue
    }
    /// Hot cues.
    pub fn hot_cues(&self) -> &[Option<f64>; NUM_HOT_CUES] {
        &self.hot_cues
    }
    /// Headphone cue flag.
    pub fn pfl(&self) -> bool {
        self.pfl
    }
    /// Set headphone cue flag.
    pub fn set_pfl(&mut self, on: bool) {
        self.pfl = on;
    }
    /// Sync master flag.
    pub fn is_sync_master(&self) -> bool {
        self.sync_master
    }
    /// Set sync master flag.
    pub fn set_sync_master(&mut self, on: bool) {
        self.sync_master = on;
    }
    /// Synced flag (for UI).
    pub fn is_synced(&self) -> bool {
        self.synced
    }
    /// Set synced flag.
    pub fn set_synced(&mut self, on: bool) {
        self.synced = on;
        if !on {
            self.sync_nudge = 1.0;
        }
    }
    /// Key lock flag.
    pub fn keylock(&self) -> bool {
        self.keylock
    }
    /// Slip flag.
    pub fn slip(&self) -> bool {
        self.slip
    }
    /// Quantise flag.
    pub fn quantize(&self) -> bool {
        self.quantize
    }
    /// Reverse flag.
    pub fn reverse(&self) -> bool {
        self.reverse
    }
    /// Scratching flag.
    pub fn scratching(&self) -> bool {
        self.scratching
    }
    /// Pitch shift in semitones.
    pub fn pitch_semitones(&self) -> f32 {
        self.pitch_semitones
    }
    /// Whether the track ended (auto-stopped at the end).
    pub fn ended(&self) -> bool {
        self.ended
    }
    /// Peak meter.
    pub fn meter(&self) -> &PeakMeter {
        &self.meter
    }
    /// Effect slots.
    pub fn fx(&self) -> &[FxSlot] {
        &self.fx
    }
    /// Mutable effect slot.
    pub fn fx_mut(&mut self, slot: usize) -> Option<&mut FxSlot> {
        self.fx.get_mut(slot)
    }
    /// Track length in frames.
    pub fn frames(&self) -> f64 {
        self.track.as_ref().map(|t| t.frames() as f64).unwrap_or(0.0)
    }

    // ------------------------------------------------------------------
    // Loading
    // ------------------------------------------------------------------

    /// Load a track. Returns the previous track so the caller can drop it off-thread.
    pub fn load(&mut self, track: Arc<Track>) -> Option<Arc<Track>> {
        self.playing = false;
        self.cue_preview = false;
        self.ended = false;
        // The engine takes the previous grid out first (`take_grid`) so it is dropped off the
        // audio thread; cloning the track's `Arc` does not allocate.
        self.grid = track.beatgrid.clone();
        self.grid_seg.set(0);
        // Cue on the first beat of the track.
        self.position = 0.0;
        self.slip_position = 0.0;
        self.cue = self
            .grid
            .as_deref()
            .map(|g| g.first_beat_secs() * self.sample_rate as f64)
            .filter(|f| *f >= 0.0 && *f < track.frames() as f64)
            .unwrap_or(0.0);
        self.hot_cues = [None; NUM_HOT_CUES];
        self.loop_state = LoopState::default();
        self.perf = perf::PerfState::default();
        self.rate = 0.0;
        self.wsola.reset(self.position);
        self.wsola_active = false;
        self.synced = false;
        self.sync_nudge = 1.0;
        self.eq.reset();
        self.filter.reset();
        self.update_gain(Some(&track));
        self.stem_mix.reset_for_new_track();
        self.stemfx.reset_for_new_track();
        self.track.replace(track)
    }

    /// Eject the current track.
    pub fn eject(&mut self) -> Option<Arc<Track>> {
        self.playing = false;
        self.cue_preview = false;
        self.position = 0.0;
        self.slip_position = 0.0;
        self.grid = None;
        self.grid_seg.set(0);
        self.loop_state = LoopState::default();
        self.perf = perf::PerfState::default();
        self.hot_cues = [None; NUM_HOT_CUES];
        self.synced = false;
        self.update_gain(None);
        self.track.take()
    }

    fn update_gain(&mut self, track: Option<&Arc<Track>>) {
        let auto = track.map(|t| t.gain_db).unwrap_or(0.0);
        self.gain.set_target(db_to_lin(self.trim_db + auto));
    }

    // ------------------------------------------------------------------
    // Transport
    // ------------------------------------------------------------------

    /// Start playback.
    pub fn play(&mut self) {
        if self.track.is_none() {
            return;
        }
        if self.ended {
            self.ended = false;
            if self.position >= self.frames() - 1.0 {
                self.seek(self.cue);
            }
        }
        self.playing = true;
        self.cue_preview = false;
    }

    /// Pause playback.
    pub fn pause(&mut self) {
        self.playing = false;
        self.cue_preview = false;
    }

    /// Toggle play/pause.
    pub fn toggle_play(&mut self) {
        if self.playing {
            self.pause();
        } else {
            self.play();
        }
    }

    /// CDJ-style cue button press.
    pub fn cue_press(&mut self) {
        if self.track.is_none() {
            return;
        }
        if self.playing && !self.cue_preview {
            self.pause();
            self.seek(self.cue);
        } else if (self.position - self.cue).abs() < 2.0 || self.cue_preview {
            // Preview from cue while held.
            self.seek(self.cue);
            self.playing = true;
            self.cue_preview = true;
        } else {
            self.set_cue_here();
        }
    }

    /// Cue button released.
    pub fn cue_release(&mut self) {
        if self.cue_preview {
            self.playing = false;
            self.cue_preview = false;
            self.seek(self.cue);
        }
    }

    /// Jump to cue and play.
    pub fn cue_play(&mut self) {
        if self.track.is_none() {
            return;
        }
        self.seek(self.cue);
        self.cue_preview = false;
        self.playing = true;
    }

    /// Set the main cue point at the (quantised) current position.
    pub fn set_cue_here(&mut self) {
        self.cue = self.quantize_frame(self.position);
    }

    /// Set the main cue point.
    pub fn set_cue(&mut self, frame: f64) {
        self.cue = frame.clamp(0.0, self.frames().max(0.0));
    }

    /// Hard seek to a frame (clears key-lock state, respects slip).
    pub fn seek(&mut self, frame: f64) {
        let max = (self.frames() - 1.0).max(0.0);
        self.position = frame.clamp(0.0, max);
        if !self.slipping() || !self.playing {
            self.slip_position = self.position;
        }
        self.ended = false;
        self.wsola.reset(self.position);
    }

    /// Seek to a fraction of the track.
    pub fn seek_fraction(&mut self, frac: f64) {
        let f = self.frames();
        self.seek(frac.clamp(0.0, 1.0) * f);
    }

    /// Seek relative to current position.
    pub fn seek_relative(&mut self, delta: f64) {
        self.seek(self.position + delta);
    }

    /// Jump `beats` beats (negative = back) along the grid, keeping the phase in the beat.
    pub fn beat_jump(&mut self, beats: i32) {
        let Some(mut target) = self.frame_plus_beats(self.position, beats as f64) else {
            return;
        };
        // A whole number of bars while stopped with quantise on lands on a bar line (playing, it
        // keeps the position in the bar, which is what the same number of beats already does).
        if self.quantize && !self.playing && self.is_whole_bars(f64::from(beats)) {
            if let Some(b) = self.beat_at_frame(target) {
                let n = f64::from(self.beats_per_bar());
                let off = self.bar_origin();
                if let Some(f) = self.frame_of_beat(off + n * ((b - off) / n).round()) {
                    target = f.clamp(0.0, self.frames().max(0.0));
                }
            }
        }
        // Move the loop along with the jump so "loop + beat jump" works as a roll.
        if self.loop_state.active {
            let shift = target - self.position;
            self.loop_state.start += shift;
            self.loop_state.end += shift;
        }
        self.seek(target);
    }

    /// Hot cue press: set if empty, otherwise jump (and play if quantised-playing).
    pub fn hot_cue(&mut self, n: usize) {
        if self.track.is_none() || n >= NUM_HOT_CUES {
            return;
        }
        match self.hot_cues[n] {
            None => self.hot_cues[n] = Some(self.quantize_frame(self.position)),
            Some(frame) => {
                let target = self.phase_preserving_target(frame);
                self.seek(target);
                if !self.playing {
                    // Hot cue while paused acts like a stutter preview start.
                    self.playing = true;
                    self.cue_preview = true;
                }
            }
        }
    }

    /// Delete a hot cue.
    pub fn delete_hot_cue(&mut self, n: usize) {
        if n < NUM_HOT_CUES {
            self.hot_cues[n] = None;
        }
    }

    /// Set a hot cue explicitly.
    pub fn set_hot_cue(&mut self, n: usize, frame: f64) {
        if n < NUM_HOT_CUES {
            self.hot_cues[n] = Some(frame.clamp(0.0, self.frames().max(0.0)));
        }
    }

    /// When quantise is on and we're playing, keep the sub-beat phase when jumping.
    fn phase_preserving_target(&self, target: f64) -> f64 {
        if !(self.quantize && self.playing) {
            return target;
        }
        match (self.beat_at_frame(self.position), self.beat_at_frame(target)) {
            (Some(cur), Some(tb)) => self.frame_of_beat(tb.round() + cur - cur.floor()).unwrap_or(target),
            _ => target,
        }
    }

    /// Snap a frame to the nearest beat if quantise is enabled.
    fn quantize_frame(&self, frame: f64) -> f64 {
        if !self.quantize {
            return frame;
        }
        match self.beat_at_frame(frame).and_then(|b| self.frame_of_beat(b.round())) {
            Some(f) => f.clamp(0.0, self.frames().max(0.0)),
            None => frame,
        }
    }

    // ------------------------------------------------------------------
    // Rate / tempo
    // ------------------------------------------------------------------

    /// Set tempo ratio (clamped to 0.25..4).
    pub fn set_tempo(&mut self, ratio: f64) {
        self.tempo = ratio.clamp(0.25, 4.0);
    }
    /// Reset tempo.
    pub fn reset_tempo(&mut self) {
        self.tempo = 1.0;
    }
    /// Temporary bend multiplier.
    pub fn set_bend(&mut self, mult: f64) {
        self.bend = mult.clamp(0.5, 2.0);
    }
    /// Key lock on/off.
    pub fn set_keylock(&mut self, on: bool) {
        if on != self.keylock {
            self.keylock = on;
            self.wsola.reset(self.position);
        }
    }
    /// Pitch shift in semitones (−12..12).
    pub fn set_pitch_semitones(&mut self, semis: f32) {
        self.pitch_semitones = semis.clamp(-12.0, 12.0);
    }
    /// Pitch ratio from the semitone knob (or the key cue override).
    #[inline]
    fn pitch_ratio(&self) -> f64 {
        2f64.powf(self.effective_semitones() as f64 / 12.0)
    }
    /// Reverse on/off.
    pub fn set_reverse(&mut self, on: bool) {
        self.reverse = on;
    }
    /// Slip mode on/off.
    pub fn set_slip(&mut self, on: bool) {
        self.slip = on;
        if !self.slipping() {
            self.slip_position = self.position;
        }
    }
    /// Quantise on/off.
    pub fn set_quantize(&mut self, on: bool) {
        self.quantize = on;
    }
    /// Scratch (touch) on/off.
    pub fn set_scratching(&mut self, on: bool) {
        if on && !self.scratching {
            self.scratch_velocity = 0.0;
        }
        if !on && self.scratching {
            // Release: return to slip position if slipping.
            if self.slipping() && self.playing {
                self.position = self.slip_position;
            }
            self.wsola.reset(self.position);
        }
        self.scratching = on;
    }
    /// Scratch velocity in source frames per output frame.
    pub fn set_scratch_velocity(&mut self, v: f64) {
        self.scratch_velocity = v.clamp(-32.0, 32.0);
    }
    /// Sync phase lock: rate correction on top of tempo × bend (1 = none), clamped to ±4 %.
    pub fn set_sync_nudge(&mut self, ratio: f64) {
        self.sync_nudge = if ratio.is_finite() { ratio.clamp(0.96, 1.04) } else { 1.0 };
    }

    /// Nominal (non-scratch) playback rate including direction.
    #[inline]
    fn nominal_rate(&self) -> f64 {
        let mut r = self.tempo * self.bend * self.sync_nudge;
        if !self.effective_keylock() {
            r *= self.pitch_ratio();
        }
        if self.reverse {
            -r
        } else {
            r
        }
    }

    // ------------------------------------------------------------------
    // Loops
    // ------------------------------------------------------------------

    /// Loop in.
    pub fn loop_in(&mut self) {
        if self.track.is_none() {
            return;
        }
        self.loop_state.start = self.quantize_frame(self.position);
        self.loop_state.pending_in = true;
        self.loop_state.active = false;
    }

    /// Loop out (activates the loop).
    pub fn loop_out(&mut self) {
        if self.track.is_none() {
            return;
        }
        let end = self.quantize_frame(self.position);
        if !self.loop_state.pending_in {
            // Loop-out without loop-in: use the current loop start if sensible.
            if self.loop_state.start >= end {
                return;
            }
        }
        if end - self.loop_state.start < MIN_LOOP_FRAMES {
            return;
        }
        self.loop_state.end = end;
        self.loop_state.pending_in = false;
        self.activate_loop();
    }

    /// Toggle an auto loop of `beats` beats at the current (quantised) position.
    pub fn auto_loop(&mut self, beats: f64) {
        if self.track.is_none() || beats <= 0.0 {
            return;
        }
        let Some(b) = self.beat_at_frame(self.position) else {
            return;
        };
        // Snap to the beat at or before the playhead so the loop starts "now". The loop holds
        // `beats` real beats of the grid, however its tempo changes.
        let start_beat = match (self.quantize, beats >= 1.0) {
            (false, _) => b,
            // Whole bars start on a bar line, whatever beat of the bar the playhead is on.
            (true, true) if self.is_whole_bars(beats) => self.bar_start_beat(b),
            (true, true) => b.floor(),
            (true, false) => (b / beats).floor() * beats,
        };
        let (Some(start), Some(end)) =
            (self.frame_of_beat(start_beat), self.frame_of_beat(start_beat + beats))
        else {
            return;
        };
        let start = if self.quantize { start.max(0.0) } else { self.position };
        let len = (end - start).max(MIN_LOOP_FRAMES);
        if self.loop_state.active && (self.loop_state.len() - len).abs() < 1.0 {
            self.exit_loop();
            return;
        }
        self.loop_state.start = start;
        self.loop_state.end = (start + len).min(self.frames());
        self.loop_state.pending_in = false;
        self.activate_loop();
    }

    /// Halve the loop length.
    pub fn loop_halve(&mut self) {
        let len = self.loop_state.len();
        if len / 2.0 >= MIN_LOOP_FRAMES {
            let end = self.loop_end_scaled(0.5).unwrap_or(self.loop_state.start + len / 2.0);
            if end - self.loop_state.start >= MIN_LOOP_FRAMES {
                self.loop_state.end = end;
                self.wrap_into_loop();
            }
        }
    }

    /// Double the loop length.
    pub fn loop_double(&mut self) {
        let len = self.loop_state.len();
        let new_end = self.loop_end_scaled(2.0).unwrap_or(self.loop_state.start + len * 2.0);
        if len > 0.0 && new_end <= self.frames() {
            self.loop_state.end = new_end;
        }
    }

    /// Loop end for a loop `factor` times as many beats long (follows a variable grid).
    fn loop_end_scaled(&self, factor: f64) -> Option<f64> {
        let b0 = self.beat_at_frame(self.loop_state.start)?;
        let b1 = self.beat_at_frame(self.loop_state.end)?;
        self.frame_of_beat(b0 + (b1 - b0) * factor)
    }

    /// Exit when active, re-enter the previous loop when inactive.
    pub fn reloop(&mut self) {
        if self.loop_state.active {
            self.exit_loop();
        } else if self.loop_state.len() >= MIN_LOOP_FRAMES {
            // Jump back into the stored loop keeping the beat phase.
            let target = self.phase_preserving_target(self.loop_state.start);
            self.activate_loop();
            if target >= self.loop_state.start && target < self.loop_state.end {
                self.position = target;
            } else {
                self.position = self.loop_state.start;
            }
            self.wsola.reset(self.position);
        }
    }

    /// Exit the loop.
    pub fn exit_loop(&mut self) {
        if self.loop_state.active {
            self.loop_state.active = false;
            if self.slipping() && self.playing {
                self.position = self.slip_position;
                self.wsola.reset(self.position);
            }
        }
    }

    fn activate_loop(&mut self) {
        if self.loop_state.len() < MIN_LOOP_FRAMES {
            return;
        }
        self.loop_state.active = true;
        self.wrap_into_loop();
    }

    fn wrap_into_loop(&mut self) {
        let ls = self.loop_state;
        if ls.active && (self.position < ls.start || self.position >= ls.end) {
            self.position = ls.start + (self.position - ls.start).rem_euclid(ls.len());
            self.wsola.reset(self.position);
        }
    }

    // ------------------------------------------------------------------
    // Mixer-side parameters
    // ------------------------------------------------------------------

    /// Channel trim in dB (−24..+12).
    pub fn set_trim_db(&mut self, db: f32) {
        self.trim_db = db.clamp(-24.0, 12.0);
        let auto = self.track.as_ref().map(|t| t.gain_db).unwrap_or(0.0);
        self.gain.set_target(db_to_lin(self.trim_db + auto));
    }
    /// EQ gains in dB.
    pub fn set_eq(&mut self, low: f32, mid: f32, high: f32) {
        self.eq.set_gains_db(low, mid, high);
        self.stemfx.set_eq(low, mid, high);
    }
    /// DJ filter knob.
    pub fn set_filter(&mut self, pos: f32) {
        self.filter.set_position(pos);
        self.stemfx.set_deck_filter(pos);
    }
    /// Select effect in a slot.
    pub fn fx_select(&mut self, slot: usize, kind: FxKind) {
        if let Some(s) = self.fx.get_mut(slot) {
            s.set_kind(kind);
        }
    }

    // ------------------------------------------------------------------
    // Audio
    // ------------------------------------------------------------------

    /// Render `out.len()/2` frames of post-EQ/filter/FX, pre-fader audio.
    pub fn process(&mut self, out: &mut [f32]) {
        let frames = out.len() / 2;
        let Some(track) = self.track.clone() else {
            out.iter_mut().for_each(|s| *s = 0.0);
            self.rate = 0.0;
            self.meter.process(out, 0.9);
            return;
        };

        // Target rate.
        let ext = self.external_target();
        if let Some(r) = ext {
            // The control record owns the transport.
            self.playing = r.abs() > 1e-3;
            self.cue_preview = false;
        }
        let target_rate = if let Some(r) = ext {
            r
        } else if self.scratching {
            self.scratch_velocity
        } else if self.playing {
            self.nominal_rate()
        } else {
            0.0
        };

        // Slip playhead keeps running at the nominal rate while playing.
        if self.playing && self.slipping() {
            self.slip_position += self.nominal_rate() * frames as f64;
            let max = track.frames() as f64;
            if self.slip_position >= max {
                self.slip_position = max - 1.0;
            } else if self.slip_position < 0.0 {
                self.slip_position = 0.0;
            }
        }

        // Smooth rate changes (inertia) to avoid clicks; ~8 ms time constant.
        // Immediate when starting from stop, so play is snappy.
        let use_keylock = self.effective_keylock()
            && !self.scratching
            && target_rate > 0.0
            && (0.5..=2.0).contains(&target_rate)
            && (self.tempo * self.bend - 1.0).abs() + (self.pitch_ratio() - 1.0).abs() > 1e-4;
        let use_keylock = if ext.is_some() { self.external_keylock(target_rate) } else { use_keylock };
        self.stem_mix.begin_block(frames, track.stems().is_some());
        // Per-stem effects: render the stems apart while any is wanted (see `stemfx.rs`).
        let fx_mode = self.stemfx_begin_block(frames, track.stems().is_some());
        let lanes = fx_mode != crate::stemfx::Mode::Off;

        if use_keylock {
            if !self.wsola_active {
                self.wsola.reset(self.position);
                self.wsola_active = true;
            }
            self.rate = target_rate;
            if lanes {
                self.render_keylock_lanes(&track, out, target_rate, fx_mode);
            } else {
                self.render_keylock(&track, out, target_rate);
            }
        } else {
            if self.wsola_active {
                self.wsola_active = false;
            }
            if lanes {
                self.render_direct_lanes(&track, out, target_rate);
            } else {
                self.render_direct(&track, out, target_rate);
            }
        }

        // End of track handling.
        let max = track.frames() as f64;
        if !self.loop_state.active {
            if self.position >= max - 1.0 && target_rate > 0.0 {
                self.position = max - 1.0;
                self.playing = false;
                self.ended = true;
                self.rate = 0.0;
            } else if self.position <= 0.0 && target_rate < 0.0 {
                self.position = 0.0;
                if !self.scratching {
                    self.playing = false;
                }
                self.rate = 0.0;
            }
        }
        if !self.slipping() || !self.playing {
            self.slip_position = self.position;
        }
        self.update_slicer();

        // Gain, EQ, filter, FX, meter.
        let g = self.gain.advance(frames);
        if (g - 1.0).abs() > 1e-6 {
            out.iter_mut().for_each(|s| *s *= g);
        }
        self.eq.process(out);
        self.filter.process(out);
        let ctx = FxContext {
            sample_rate: self.sample_rate as f32,
            bpm: self.effective_bpm() as f32,
            beat_phase: self.beat_phase() as f32,
            // Hosted plugins (CLAP): song position and transport state.
            beat_position: self.beat_position(),
            playing: self.playing,
        };
        if lanes {
            self.stemfx.process(out, g, &mut self.fx, &ctx);
        } else {
            for fx in self.fx.iter_mut() {
                fx.process(out, &ctx);
            }
        }
        self.meter.process(out, 0.85);
    }

    /// Variable-rate Hermite playback (vinyl behaviour: pitch follows speed).
    fn render_direct(&mut self, track: &Arc<Track>, out: &mut [f32], target_rate: f64) {
        let stems_bypass = self.stem_mix.bypass();
        let stem_mix = self.stem_mix.clone();
        let inv_frames = 1.0 / (out.len() / 2).max(1) as f32;
        let frames = out.len() / 2;
        self.direct_core(track.frames() as f64, frames, target_rate, |i, pos| {
            let (l, r) = match pos {
                None => (0.0, 0.0),
                Some(pos) if stems_bypass => track.frame_interp(pos),
                Some(pos) => {
                    let gains = stem_mix.gains_at((i + 1) as f32 * inv_frames);
                    crate::stems::StemSource::new(track, gains).frame_interp(pos)
                }
            };
            out[i * 2] = l;
            out[i * 2 + 1] = r;
        });
    }

    /// The direct playhead: advances `position`/`rate` over `frames` output frames and calls
    /// `read(i, Some(pos))` for each frame to render (`None` for a silent one).
    fn direct_core(
        &mut self,
        max: f64,
        frames: usize,
        target_rate: f64,
        mut read: impl FnMut(usize, Option<f64>),
    ) {
        let ls = self.loop_state;
        // Inertia coefficient: fast when scratching for tight response.
        let coeff = if self.scratching { 0.6 } else { 0.9975 };
        let coeff = if self.ext_rate.is_some() { EXT_RATE_COEFF } else { coeff };
        let mut pos = self.position;
        let mut rate = self.rate;
        if rate == 0.0 && target_rate != 0.0 && !self.scratching {
            rate = target_rate; // snappy start
        }
        for i in 0..frames {
            rate = target_rate + (rate - target_rate) * coeff;
            if rate.abs() < 1e-6 {
                read(i, None);
                continue;
            }
            read(i, Some(pos));
            pos += rate;
            if ls.active {
                if pos >= ls.end || pos < ls.start {
                    pos = ls.start + (pos - ls.start).rem_euclid(ls.len());
                }
            } else if pos >= max || pos < 0.0 {
                pos = pos.clamp(0.0, max - 1.0);
                // Fill the rest with silence.
                rate = 0.0;
            }
        }
        self.position = pos;
        self.rate = rate;
    }

    /// Key-locked playback through the WSOLA stretcher.
    fn render_keylock(&mut self, track: &Arc<Track>, out: &mut [f32], rate: f64) {
        let pitch = self.pitch_ratio();
        let ls = self.loop_state;
        let stems = if self.stem_mix.bypass() {
            crate::stems::StemSource::original(track)
        } else {
            crate::stems::StemSource::new(track, self.stem_mix.gains_end())
        };
        if ls.active {
            let src = LoopedSource { track: &stems, start: ls.start, end: ls.end };
            self.wsola.process(&src, rate, pitch, out);
        } else {
            self.wsola.process(&stems, rate, pitch, out);
        }
        self.keylock_finish(track, rate);
    }

    /// After a stretcher block: keep its playhead inside the loop and derive the audible position.
    fn keylock_finish(&mut self, track: &Arc<Track>, rate: f64) {
        let ls = self.loop_state;
        if ls.active {
            // Keep the stretcher's playhead inside the loop.
            let p = self.wsola.position();
            if p >= ls.end {
                let wrapped = ls.start + (p - ls.start).rem_euclid(ls.len());
                self.wsola.set_position(wrapped);
            }
        }
        // Audible position lags the read position by the buffered output.
        let lag = self.wsola.buffered() as f64 * rate;
        let mut p = self.wsola.position() - lag;
        if ls.active {
            p = ls.start + (p - ls.start).rem_euclid(ls.len());
        }
        self.position = p.clamp(0.0, (track.frames() as f64 - 1.0).max(0.0));
    }

    // ------------------------------------------------------------------
    // DVS: external rate source and input pass-through
    // ------------------------------------------------------------------

    /// Let an external source (timecode) drive the playback rate. `Some(speed)`
    /// takes over the transport (play state follows the speed; 0 = stopped),
    /// `None` returns control to the deck. With `follow_tempo` the tempo slider
    /// and bend multiply the external speed.
    pub fn set_external_rate(&mut self, rate: Option<f64>, follow_tempo: bool) {
        if self.ext_rate.is_some() && rate.is_none() {
            // Hand back: keep playing at the internal tempo only if the record was moving.
            self.playing = self.track.is_some() && self.rate.abs() > 0.05;
        }
        self.ext_rate = rate.map(|r| if r.is_finite() { r.clamp(-8.0, 8.0) } else { 0.0 });
        self.ext_follow_tempo = follow_tempo;
    }

    /// External speed currently imposed (before the tempo multiplier).
    pub fn external_rate(&self) -> Option<f64> {
        self.ext_rate
    }

    #[inline]
    fn external_target(&self) -> Option<f64> {
        self.ext_rate.map(|r| if self.ext_follow_tempo { r * self.tempo * self.bend } else { r })
    }

    /// Key lock under external control: only close to nominal speed, forwards,
    /// with a little hysteresis; scratching and big pitch rides use direct playback.
    fn external_keylock(&self, rate: f64) -> bool {
        let range = if self.wsola_active { 0.75..=1.33 } else { 0.8..=1.25 };
        self.keylock && range.contains(&rate)
    }

    /// Render live input (interleaved stereo) through the deck's gain, EQ, filter,
    /// FX and meter instead of the track ("through" mode for real records).
    pub fn process_through(&mut self, input: &[f32], out: &mut [f32]) {
        let n = out.len().min(input.len());
        out[..n].copy_from_slice(&input[..n]);
        out[n..].iter_mut().for_each(|s| *s = 0.0);
        let g = db_to_lin(self.trim_db);
        if (g - 1.0).abs() > 1e-6 {
            out.iter_mut().for_each(|s| *s *= g);
        }
        self.eq.process(out);
        self.filter.process(out);
        let ctx = FxContext {
            sample_rate: self.sample_rate as f32,
            bpm: self.effective_bpm() as f32,
            beat_phase: self.beat_phase() as f32,
            // Hosted plugins (CLAP): song position and transport state.
            beat_position: self.beat_position(),
            playing: self.playing,
        };
        for fx in self.fx.iter_mut() {
            fx.process(out, &ctx);
        }
        self.meter.process(out, 0.85);
    }

    /// Publish state into the shared atomics.
    pub fn publish(&self, st: &crate::state::DeckState) {
        st.loaded.store(self.track.is_some(), std::sync::atomic::Ordering::Relaxed);
        st.position.set(self.position);
        st.slip_position.set(self.slip_position);
        st.frames.set(self.frames());
        st.playing.store(self.playing, std::sync::atomic::Ordering::Relaxed);
        st.bpm.set(self.effective_bpm() as f32);
        st.track_bpm.set(self.local_bpm() as f32);
        st.beat_phase.set(self.beat_phase() as f32);
        st.bar_phase.set(self.bar_phase() as f32);
        st.beats_per_bar.store(self.beats_per_bar(), std::sync::atomic::Ordering::Relaxed);
        st.tempo.set(self.tempo);
        st.pitch_semitones.set(self.pitch_semitones);
        st.keylock.store(self.keylock, std::sync::atomic::Ordering::Relaxed);
        st.slip.store(self.slip, std::sync::atomic::Ordering::Relaxed);
        st.quantize.store(self.quantize, std::sync::atomic::Ordering::Relaxed);
        st.reverse.store(self.reverse, std::sync::atomic::Ordering::Relaxed);
        st.scratching.store(self.scratching, std::sync::atomic::Ordering::Relaxed);
        st.master.store(self.sync_master, std::sync::atomic::Ordering::Relaxed);
        st.synced.store(self.synced, std::sync::atomic::Ordering::Relaxed);
        st.loop_active.store(self.loop_state.active, std::sync::atomic::Ordering::Relaxed);
        st.loop_start.set(self.loop_state.start);
        st.loop_end.set(self.loop_state.end);
        st.cue.set(self.cue);
        for (i, c) in self.hot_cues.iter().enumerate() {
            st.hot_cues[i].set(c.unwrap_or(f64::NAN));
        }
        let hold = self.meter.hold();
        st.peak_l.set(hold[0]);
        st.peak_r.set(hold[1]);
        st.pfl.store(self.pfl, std::sync::atomic::Ordering::Relaxed);
        st.grid_anchor.set(self.grid_anchor_frame());
        st.ended.store(self.ended, std::sync::atomic::Ordering::Relaxed);
        self.publish_perf(st);
        self.stem_mix.publish(self.track.as_ref().is_some_and(|t| t.stems().is_some()), &st.stems);
        self.stemfx.publish(&st.stems.fx);
    }

    // ---- stems ----
    /// Per-stem gain, mute and solo controls.
    pub fn stem_mix_mut(&mut self) -> &mut crate::stems::StemMix {
        &mut self.stem_mix
    }
    /// Per-stem effects: FX slot routing and stem filters.
    pub fn stemfx_mut(&mut self) -> &mut crate::stemfx::StemFx {
        &mut self.stemfx
    }
    /// Per-stem effects (read access).
    pub fn stemfx(&self) -> &crate::stemfx::StemFx {
        &self.stemfx
    }
}

// ---- hosted plugins (CLAP) ----

impl Deck {
    /// Beats since the grid anchor at the playhead (0 without a grid): the song position hosted
    /// plugins see.
    pub fn beat_position(&self) -> f64 {
        self.beat_at_frame(self.position).unwrap_or(0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone_track(sr: u32, secs: f64, bpm: f64) -> Arc<Track> {
        let frames = (sr as f64 * secs) as usize;
        let mut t = Track::silent(frames, sr);
        for i in 0..frames {
            let s = (2.0 * std::f32::consts::PI * 440.0 * i as f32 / sr as f32).sin() * 0.5;
            t.samples[i * 2] = s;
            t.samples[i * 2 + 1] = s;
        }
        t.beatgrid = TempoMap::constant(bpm, 0.0).map(Arc::new);
        Arc::new(t)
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
    fn plays_and_advances() {
        let mut d = Deck::new(48_000, 512);
        d.load(tone_track(48_000, 2.0, 120.0));
        d.play();
        let mut out = vec![0.0; 512 * 2];
        for _ in 0..10 {
            d.process(&mut out);
        }
        assert!((d.position() - 5120.0).abs() < 1.0);
        assert!(d.is_playing());
    }

    #[test]
    fn tempo_changes_pitch_without_keylock() {
        let mut d = Deck::new(48_000, 1024);
        d.load(tone_track(48_000, 4.0, 120.0));
        d.set_tempo(1.5);
        d.play();
        let mut out = vec![0.0; 48_000 * 2];
        // Let the rate settle first.
        d.process(&mut out);
        d.process(&mut out);
        let zc = zero_crossings(&out);
        assert!((zc as i64 - 1320).abs() < 40, "zc {zc}"); // 440*1.5 Hz → 1320 crossings/s
    }

    #[test]
    fn keylock_preserves_pitch() {
        let mut d = Deck::new(48_000, 1024);
        d.load(tone_track(48_000, 4.0, 120.0));
        d.set_tempo(1.5);
        d.set_keylock(true);
        d.play();
        let mut out = vec![0.0; 48_000 * 2];
        d.process(&mut out);
        d.process(&mut out);
        let zc = zero_crossings(&out);
        assert!((zc as i64 - 880).abs() < 40, "zc {zc}");
        // Position advanced at 1.5x.
        assert!((d.position() - 48_000.0 * 3.0).abs() < 3_000.0, "pos {}", d.position());
    }

    #[test]
    fn auto_loop_wraps() {
        let sr = 48_000;
        let mut d = Deck::new(sr, 512);
        d.load(tone_track(sr, 10.0, 120.0)); // beat = 24_000 frames
        d.play();
        d.auto_loop(1.0);
        let ls = d.loop_state();
        assert!(ls.active);
        assert_eq!(ls.start, 0.0);
        assert_eq!(ls.end, 24_000.0);
        let mut out = vec![0.0; 512 * 2];
        for _ in 0..100 {
            d.process(&mut out);
        }
        assert!(d.position() < 24_000.0);
        d.loop_halve();
        assert_eq!(d.loop_state().end, 12_000.0);
        d.exit_loop();
        assert!(!d.loop_state().active);
    }

    #[test]
    fn cue_behaviour() {
        let mut d = Deck::new(48_000, 512);
        d.load(tone_track(48_000, 10.0, 120.0));
        d.set_quantize(false);
        d.seek(1000.0);
        d.cue_press(); // paused, not at cue → set cue here
        assert_eq!(d.cue(), 1000.0);
        d.play();
        let mut out = vec![0.0; 512 * 2];
        d.process(&mut out);
        d.cue_press(); // playing → stop and return to cue
        assert!(!d.is_playing());
        assert_eq!(d.position(), 1000.0);
        d.cue_press(); // at cue → preview
        assert!(d.is_playing());
        d.process(&mut out);
        d.cue_release();
        assert!(!d.is_playing());
        assert_eq!(d.position(), 1000.0);
    }

    #[test]
    fn hot_cues_and_beat_jump() {
        let mut d = Deck::new(48_000, 512);
        d.load(tone_track(48_000, 10.0, 120.0));
        d.seek(24_000.0 + 100.0);
        d.hot_cue(0); // quantised to beat 1
        assert_eq!(d.hot_cues()[0], Some(24_000.0));
        d.beat_jump(2);
        assert!((d.position() - (72_000.0 + 100.0)).abs() < 1.0);
        d.hot_cue(0);
        assert_eq!(d.position(), 24_000.0);
        d.delete_hot_cue(0);
        assert_eq!(d.hot_cues()[0], None);
    }

    #[test]
    fn slip_mode_returns_after_loop() {
        let sr = 48_000;
        let mut d = Deck::new(sr, 480);
        d.load(tone_track(sr, 10.0, 120.0));
        d.set_slip(true);
        d.play();
        let mut out = vec![0.0; 480 * 2];
        for _ in 0..100 {
            d.process(&mut out); // 1 s
        }
        d.auto_loop(0.25); // 6000 frames
        for _ in 0..100 {
            d.process(&mut out); // another 1 s inside the loop
        }
        assert!(d.position() < 48_000.0 + 6_000.0);
        d.exit_loop();
        assert!((d.position() - 96_000.0).abs() < 1_000.0, "pos {}", d.position());
    }

    #[test]
    fn stops_at_end() {
        let mut d = Deck::new(48_000, 512);
        d.load(tone_track(48_000, 0.05, 120.0)); // 2400 frames
        d.play();
        let mut out = vec![0.0; 512 * 2];
        for _ in 0..10 {
            d.process(&mut out);
        }
        assert!(!d.is_playing());
        assert!(d.ended());
    }
}
