//! Deck performance features on the UI side: pad modes, hot cue labels/colours,
//! saved loop slots, tap tempo and beat grid editing (with library persistence).
//!
//! The engine only knows frame positions; labels, colours and saved loop slots live
//! here and are persisted through [`StoredCues`].

use crate::app::DjCraftApp;
use crate::ui::theme::hot_cue_colors;
use djcraft_engine::deck::{KEY_CUE_SEMITONES, LOOP_ROLL_BEATS};
use djcraft_engine::track::NUM_HOT_CUES;
use djcraft_engine::Command;
use djcraft_library::model::{CueMeta, SavedLoop, StoredCues};
use std::cell::Cell;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

/// Number of performance pads per deck.
pub const NUM_PADS: usize = 8;

/// Number of saved loop slots per track.
pub const NUM_SAVED_LOOPS: usize = 8;

/// What the 8 performance pads do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PadMode {
    /// Set / jump to hot cues.
    #[default]
    HotCue,
    /// Momentary loop roll (1/16 … 8 beats) with a hidden playhead.
    Roll,
    /// Jump between the 8 one-beat slices of the current 8-beat window.
    Slice,
    /// Re-trigger the selected hot cue with a key shift of −4 … +3 semitones.
    Keys,
    /// Recall / save saved loop slots.
    SavedLoop,
}

impl PadMode {
    /// All modes, in selector order (same order as the MIDI `pad_mode` values).
    pub const ALL: [PadMode; 5] =
        [PadMode::HotCue, PadMode::Roll, PadMode::Slice, PadMode::Keys, PadMode::SavedLoop];

    /// Short label for the selector.
    pub fn label(self) -> &'static str {
        match self {
            PadMode::HotCue => "HOT CUE",
            PadMode::Roll => "ROLL",
            PadMode::Slice => "SLICE",
            PadMode::Keys => "KEYS",
            PadMode::SavedLoop => "LOOPS",
        }
    }

    /// Tooltip.
    pub fn help(self) -> &'static str {
        match self {
            PadMode::HotCue => "Hot cues: click to set / jump, right-click to rename, colour or delete",
            PadMode::Roll => {
                "Loop roll: hold a pad for a 1/16 … 8 beat roll; playback resumes where it would have been"
            }
            PadMode::Slice => "Slice: the 8-beat window is split into 8 slices; a pad jumps to its slice",
            PadMode::Keys => "Keys: re-trigger the last used hot cue shifted −4 … +3 semitones (key lock on)",
            PadMode::SavedLoop => {
                "Saved loops: click an empty pad to save the active loop, a saved one to recall it"
            }
        }
    }

    /// Index in [`PadMode::ALL`].
    pub fn index(self) -> usize {
        PadMode::ALL.iter().position(|m| *m == self).unwrap_or(0)
    }

    /// Mode for an index (out of range = hot cue).
    pub fn from_index(i: usize) -> PadMode {
        PadMode::ALL.get(i).copied().unwrap_or_default()
    }
}

/// Tap tempo: average of the last (up to) 8 tap intervals, reset after 2 s of silence.
#[derive(Debug, Clone, Default)]
pub struct TapTempo {
    taps: Vec<f64>,
    epoch: Option<Instant>,
}

impl TapTempo {
    /// Maximum number of intervals averaged.
    pub const MAX_INTERVALS: usize = 8;
    /// Silence after which the tap sequence restarts (seconds).
    pub const RESET_SECS: f64 = 2.0;

    /// Register a tap now; returns the BPM once there are at least two taps.
    pub fn tap(&mut self) -> Option<f64> {
        let epoch = *self.epoch.get_or_insert_with(Instant::now);
        self.tap_at(epoch.elapsed().as_secs_f64())
    }

    /// Register a tap at time `t` (seconds, monotonic).
    pub fn tap_at(&mut self, t: f64) -> Option<f64> {
        if let Some(&last) = self.taps.last() {
            if t - last > Self::RESET_SECS || t <= last {
                self.taps.clear();
            }
        }
        self.taps.push(t);
        if self.taps.len() > Self::MAX_INTERVALS + 1 {
            let excess = self.taps.len() - (Self::MAX_INTERVALS + 1);
            self.taps.drain(..excess);
        }
        self.bpm()
    }

    /// Current estimate.
    pub fn bpm(&self) -> Option<f64> {
        let (first, last) = (self.taps.first()?, self.taps.last()?);
        let intervals = self.taps.len().checked_sub(1).filter(|n| *n > 0)?;
        let mean = (last - first) / intervals as f64;
        (mean > 0.0).then(|| 60.0 / mean)
    }

    /// Number of taps in the current sequence.
    pub fn count(&self) -> usize {
        self.taps.len()
    }
}

/// Per-deck performance UI state.
#[derive(Debug, Clone, Default)]
pub struct PerfUi {
    pub pad_mode: PadMode,
    /// Hot cue labels/colours.
    pub cue_meta: [CueMeta; NUM_HOT_CUES],
    /// Saved loop slots (seconds).
    pub saved_loops: [Option<SavedLoop>; NUM_SAVED_LOOPS],
    /// The hot cue used last (target of the keys mode).
    pub last_hot_cue: Option<usize>,
    /// Pads currently held (from the UI or a controller).
    pub held: [bool; NUM_PADS],
    /// Pads held with the mouse (edge detection in the deck panel).
    pub ui_held: [bool; NUM_PADS],
    /// Keys mode: pad whose key shift is active.
    pub key_pad: Option<usize>,
    /// Grid editor row visible.
    pub show_grid: bool,
    pub tap: TapTempo,
    /// The beat grid was edited and should be written to the library.
    pub grid_dirty: Cell<bool>,
    /// When the grid was last edited.
    pub grid_edit_time: Option<Instant>,
}

impl PerfUi {
    /// Forget track-specific metadata (a new track is being loaded).
    pub fn clear_track(&mut self) {
        self.cue_meta = Default::default();
        self.saved_loops = Default::default();
        self.last_hot_cue = None;
        self.key_pad = None;
        self.grid_dirty.set(false);
        self.grid_edit_time = None;
    }

    /// Restore labels/colours/saved loops from the library.
    pub fn restore(&mut self, cues: &StoredCues) {
        for (dst, src) in self.cue_meta.iter_mut().zip(cues.hot_cue_meta.iter()) {
            *dst = src.clone();
        }
        for (dst, src) in self.saved_loops.iter_mut().zip(cues.saved_loops.iter()) {
            *dst = src
                .clone()
                .filter(|l| l.end_secs > l.start_secs && l.start_secs.is_finite() && l.end_secs.is_finite());
        }
    }

    /// Write labels/colours/saved loops into `cues` (`hot_cues` must already be set).
    pub fn store(&self, cues: &mut StoredCues) {
        cues.hot_cue_meta =
            self.cue_meta
                .iter()
                .enumerate()
                .map(|(i, m)| {
                    if matches!(cues.hot_cues.get(i), Some(Some(_))) {
                        m.clone()
                    } else {
                        CueMeta::default()
                    }
                })
                .collect();
        while cues.hot_cue_meta.last().is_some_and(|m| *m == CueMeta::default()) {
            cues.hot_cue_meta.pop();
        }
        cues.saved_loops = self.saved_loops.to_vec();
        while matches!(cues.saved_loops.last(), Some(None)) {
            cues.saved_loops.pop();
        }
    }

    /// Display colour of hot cue `i`.
    pub fn cue_color(&self, i: usize) -> egui::Color32 {
        let default = hot_cue_colors().get(i).copied().unwrap_or(crate::ui::theme::tokens().text_strong);
        self.cue_meta.get(i).and_then(|m| m.color).map(u32_to_color).unwrap_or(default)
    }

    /// Label of hot cue `i` (empty = none).
    pub fn cue_label(&self, i: usize) -> &str {
        self.cue_meta.get(i).map(|m| m.label.as_str()).unwrap_or("")
    }
}

/// 0xRRGGBB → colour.
pub fn u32_to_color(c: u32) -> egui::Color32 {
    egui::Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8) // user colour
}

/// Colour → 0xRRGGBB.
pub fn color_to_u32(c: egui::Color32) -> u32 {
    ((c.r() as u32) << 16) | ((c.g() as u32) << 8) | c.b() as u32
}

/// Pad label for a loop roll length.
pub fn beats_label(beats: f64) -> String {
    if beats < 1.0 {
        format!("1/{}", (1.0 / beats).round() as u32)
    } else {
        format!("{beats}")
    }
}

impl DjCraftApp {
    // ------------------------------------------------------------------
    // Pads
    // ------------------------------------------------------------------

    /// Select a pad mode, cleaning up whatever the previous mode left engaged.
    pub fn set_pad_mode(&mut self, d: usize, mode: PadMode) {
        let Some(deck) = self.decks.get_mut(d) else {
            return;
        };
        let old = deck.perf.pad_mode;
        if old == mode {
            return;
        }
        deck.perf.pad_mode = mode;
        deck.perf.held = [false; NUM_PADS];
        match old {
            PadMode::Keys => {
                deck.perf.key_pad = None;
                self.send(Command::KeyCueEnd(d));
            }
            PadMode::Roll => self.send(Command::LoopRollRelease(d)),
            PadMode::HotCue => self.send(Command::CuePreview(d, false)),
            _ => {}
        }
    }

    /// A performance pad was pressed (`pressed = true`) or released.
    pub fn pad(&mut self, d: usize, n: usize, pressed: bool) {
        if d >= self.decks.len() || n >= NUM_PADS {
            return;
        }
        let was_held = self.decks[d].perf.held[n];
        self.decks[d].perf.held[n] = pressed;
        if pressed == was_held && !pressed {
            return;
        }
        match self.decks[d].perf.pad_mode {
            PadMode::HotCue => {
                if pressed {
                    self.hot_cue_used(d, n);
                    self.send(Command::HotCue(d, n));
                } else {
                    self.send(Command::CuePreview(d, false));
                }
            }
            PadMode::Roll => {
                // The most recently pressed pad rolls; releasing it falls back to another
                // held pad, or ends the roll.
                if pressed {
                    self.send(Command::LoopRoll(d, LOOP_ROLL_BEATS[n]));
                } else if let Some(other) = self.decks[d].perf.held.iter().rposition(|h| *h) {
                    self.send(Command::LoopRoll(d, LOOP_ROLL_BEATS[other]));
                } else {
                    self.send(Command::LoopRollRelease(d));
                }
            }
            PadMode::Slice => {
                if pressed {
                    self.send(Command::SliceJump(d, n));
                }
            }
            PadMode::Keys => {
                if pressed {
                    match self.key_cue_target(d) {
                        Some(cue) => {
                            self.decks[d].perf.last_hot_cue = Some(cue);
                            self.decks[d].perf.key_pad = Some(n);
                            self.send(Command::KeyCue(d, cue, KEY_CUE_SEMITONES[n]));
                        }
                        None => self.set_status("Keys mode: set a hot cue first"),
                    }
                }
            }
            PadMode::SavedLoop => {
                if pressed {
                    if self.decks[d].perf.saved_loops[n].is_some() {
                        self.recall_saved_loop(d, n);
                    } else {
                        self.save_loop_to_slot(d, n);
                    }
                }
            }
        }
    }

    /// Remember the hot cue used last (target of the keys mode).
    pub fn hot_cue_used(&mut self, d: usize, n: usize) {
        if let Some(deck) = self.decks.get_mut(d) {
            if n < NUM_HOT_CUES {
                deck.perf.last_hot_cue = Some(n);
            }
        }
    }

    /// Delete a hot cue together with its label/colour.
    pub fn delete_hot_cue(&mut self, d: usize, n: usize) {
        if let Some(deck) = self.decks.get_mut(d) {
            if let Some(m) = deck.perf.cue_meta.get_mut(n) {
                *m = CueMeta::default();
            }
            if deck.perf.last_hot_cue == Some(n) {
                deck.perf.last_hot_cue = None;
            }
        }
        self.send(Command::DeleteHotCue(d, n));
    }

    /// Hot cue the keys mode re-triggers: the last used one if still set, else the
    /// first set one.
    fn key_cue_target(&self, d: usize) -> Option<usize> {
        let st = self.engine.shared().decks.get(d)?;
        let is_set = |i: usize| st.hot_cues.get(i).is_some_and(|c| !c.get().is_nan());
        self.decks[d]
            .perf
            .last_hot_cue
            .filter(|i| is_set(*i))
            .or_else(|| (0..NUM_HOT_CUES).find(|i| is_set(*i)))
    }

    /// Save the active loop into a slot.
    pub fn save_loop_to_slot(&mut self, d: usize, n: usize) {
        let Some(st) = self.engine.shared().decks.get(d) else {
            return;
        };
        let (s, e) = (st.loop_start.get(), st.loop_end.get());
        if !st.loop_active.load(Ordering::Relaxed) || e <= s {
            self.set_status("No active loop to save: start a loop first");
            return;
        }
        let sr = self.sample_rate() as f64;
        if let Some(slot) = self.decks[d].perf.saved_loops.get_mut(n) {
            let label = slot.take().map(|l| l.label).unwrap_or_default();
            *slot = Some(SavedLoop { start_secs: s / sr, end_secs: e / sr, label });
            self.set_status(format!("Loop saved to slot {}", n + 1));
        }
    }

    /// Recall a saved loop slot.
    pub fn recall_saved_loop(&mut self, d: usize, n: usize) {
        let sr = self.sample_rate() as f64;
        if let Some(Some(l)) = self.decks.get(d).and_then(|k| k.perf.saved_loops.get(n)) {
            self.send(Command::RecallLoop(d, l.start_secs * sr, l.end_secs * sr));
        }
    }

    /// Delete a saved loop slot.
    pub fn delete_saved_loop(&mut self, d: usize, n: usize) {
        if let Some(slot) = self.decks.get_mut(d).and_then(|k| k.perf.saved_loops.get_mut(n)) {
            *slot = None;
        }
    }

    /// Whether saved loop `n` is the deck's active loop.
    pub fn saved_loop_active(&self, d: usize, n: usize) -> bool {
        let (Some(st), Some(Some(l))) =
            (self.engine.shared().decks.get(d), self.decks.get(d).and_then(|k| k.perf.saved_loops.get(n)))
        else {
            return false;
        };
        let sr = self.sample_rate() as f64;
        st.loop_active.load(Ordering::Relaxed)
            && (st.loop_start.get() - l.start_secs * sr).abs() < 2.0
            && (st.loop_end.get() - l.end_secs * sr).abs() < 2.0
    }

    // ------------------------------------------------------------------
    // Beat grid editing
    // ------------------------------------------------------------------

    /// Send a grid edit command and remember to persist the grid.
    pub fn grid_edit(&mut self, d: usize, cmd: Command) {
        self.send(cmd);
        if let Some(deck) = self.decks.get_mut(d) {
            deck.perf.grid_dirty.set(true);
            deck.perf.grid_edit_time = Some(Instant::now());
        }
    }

    /// Tap tempo.
    pub fn tap_tempo(&mut self, d: usize) {
        let Some(deck) = self.decks.get_mut(d) else {
            return;
        };
        if let Some(bpm) = deck.perf.tap.tap() {
            if (20.0..=400.0).contains(&bpm) {
                let bpm = (bpm * 100.0).round() / 100.0;
                self.grid_edit(d, Command::SetBpm(d, bpm));
            }
        }
    }

    /// Write an edited beat grid (BPM + first beat) to the library.
    pub fn save_deck_grid(&self, d: usize) {
        let Some(deck) = self.decks.get(d) else {
            return;
        };
        let (Some(id), Some(st)) = (deck.library_id, self.engine.shared().decks.get(d)) else {
            return;
        };
        if !deck.perf.grid_dirty.get() || deck.loading || !st.loaded.load(Ordering::Relaxed) {
            return;
        }
        let bpm = st.track_bpm.get();
        let anchor = st.grid_anchor.get();
        if bpm <= 0.0 || !anchor.is_finite() {
            return;
        }
        let sr = self.sample_rate() as f64;
        let mut lib = self.library.lock();
        let ok = lib.set_bpm(id, Some(bpm)).is_ok() && lib.set_first_beat(id, anchor / sr).is_ok();
        if ok {
            deck.perf.grid_dirty.set(false);
        } else {
            log::warn!("could not save the beat grid of track {id}");
        }
    }

    /// Per-frame housekeeping: persist grids a moment after the last edit.
    pub fn perf_housekeeping(&mut self) {
        for d in 0..self.decks.len() {
            let settled =
                self.decks[d].perf.grid_edit_time.is_some_and(|t| t.elapsed() > Duration::from_millis(800));
            if settled && self.decks[d].perf.grid_dirty.get() {
                self.save_deck_grid(d);
                self.decks[d].perf.grid_edit_time = None;
                self.browser.dirty = true;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tap_tempo_averages_and_resets() {
        let mut t = TapTempo::default();
        assert_eq!(t.tap_at(10.0), None);
        let bpm = t.tap_at(10.5).unwrap();
        assert!((bpm - 120.0).abs() < 1e-9);
        // Average over the intervals: 0.5, 0.5, 0.6 → 0.5333 s.
        t.tap_at(11.0);
        let bpm = t.tap_at(11.6).unwrap();
        assert!((bpm - 60.0 / (1.6 / 3.0)).abs() < 1e-9, "{bpm}");
        // 2 s of silence restarts the sequence.
        assert_eq!(t.tap_at(14.0), None);
        assert_eq!(t.count(), 1);
    }

    #[test]
    fn tap_tempo_uses_last_eight_intervals() {
        let mut t = TapTempo::default();
        // Four slow taps (1 s) then nine fast ones (0.5 s): only the fast ones count.
        let mut time = 0.0;
        for _ in 0..4 {
            t.tap_at(time);
            time += 1.0;
        }
        time -= 0.5;
        let mut bpm = None;
        for _ in 0..9 {
            bpm = t.tap_at(time);
            time += 0.5;
        }
        assert_eq!(t.count(), 9);
        assert!((bpm.unwrap() - 120.0).abs() < 1e-9);
        // Non-increasing timestamps restart instead of producing nonsense.
        assert_eq!(t.tap_at(0.0), None);
    }

    #[test]
    fn pad_modes_roundtrip_indices() {
        for (i, m) in PadMode::ALL.iter().enumerate() {
            assert_eq!(m.index(), i);
            assert_eq!(PadMode::from_index(i), *m);
        }
        assert_eq!(PadMode::from_index(99), PadMode::HotCue);
        assert_eq!(PadMode::ALL.len(), djcraft_midi::action::PAD_MODE_NAMES.len());
    }

    #[test]
    fn perf_store_and_restore() {
        let mut p = PerfUi::default();
        p.cue_meta[0] = CueMeta { label: "Drop".into(), color: Some(0x00ff00) };
        p.cue_meta[2] = CueMeta { label: "orphan".into(), color: None }; // cue 2 is not set
        p.saved_loops[1] = Some(SavedLoop { start_secs: 1.0, end_secs: 3.0, label: "A".into() });
        let mut cues = StoredCues { hot_cues: vec![Some(1.0), None, None], ..Default::default() };
        p.store(&mut cues);
        assert_eq!(cues.hot_cue_meta, vec![CueMeta { label: "Drop".into(), color: Some(0x00ff00) }]);
        assert_eq!(cues.saved_loops.len(), 2);
        let mut q = PerfUi::default();
        q.restore(&cues);
        assert_eq!(q.cue_label(0), "Drop");
        assert_eq!(q.cue_color(0), egui::Color32::from_rgb(0, 0xff, 0));
        assert_eq!(q.cue_color(1), hot_cue_colors()[1]);
        assert_eq!(q.saved_loops[1], p.saved_loops[1]);
        // Hostile data: oversize vectors and inverted loops are ignored.
        let bad = StoredCues {
            hot_cue_meta: vec![CueMeta::default(); 100],
            saved_loops: vec![Some(SavedLoop { start_secs: 5.0, end_secs: 1.0, label: String::new() }); 100],
            ..Default::default()
        };
        q.restore(&bad);
        assert!(q.saved_loops.iter().all(|l| l.is_none()));
        q.clear_track();
        assert_eq!(q.cue_label(0), "");
    }

    #[test]
    fn colour_conversion_roundtrips() {
        for c in hot_cue_colors() {
            assert_eq!(u32_to_color(color_to_u32(c)), c);
        }
        assert_eq!(beats_label(0.0625), "1/16");
        assert_eq!(beats_label(2.0), "2");
    }
}
