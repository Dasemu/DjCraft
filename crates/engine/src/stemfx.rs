//! Per-stem effects: a stem routing for each deck FX slot and a filter on every stem.
//!
//! # Design
//!
//! A deck normally reads its stems summed (see [`crate::stems`]) and runs one chain over the
//! sum. Effects that hit one stem need the stems apart *after* rate conversion, so while any
//! stem effect is wanted the deck renders **four stem buses** instead of one sum: the stems are
//! read at the same positions (the time stretcher cuts all four with the grain positions it
//! finds on the summed signal, so key lock stays phase-coherent) and each bus runs
//!
//! ```text
//! stem filter → deck EQ → deck DJ filter        (one copy of each per bus)
//! ```
//!
//! The deck's own EQ and filter also keep running on the sum, which keeps their state ready
//! for the switch back. Each FX slot then has one *send* per stem. The slot processes
//! `x = Σ send_s · bus_s` through the ordinary [`FxSlot`] (so built-in effects and hosted
//! plugins route identically) and the difference `y − x` is added back to the buses in
//! proportion to the sends, so the stems outside the routing are never touched and a later
//! slot still sees the earlier slot's effect on the stems it was applied to. The deck output
//! is the sum of the buses. Routing "all" is the old chain: one slot input equal to the sum.
//!
//! One effect instance per slot serves any routing, so the cost is not four chains per deck:
//! the extra cost of the split is the four reads, four EQ and filter copies and the send mix,
//! and a deck with no stem effect wanted keeps the exact old path (bit-exact bypass).
//!
//! # Click-free changes
//!
//! * Sends and the stem filters' wet amount are smoothed (≈15 ms) like the stem gains.
//! * Stem mute and solo act on the buses *before* the effects, so an echo or reverb tail keeps
//!   ringing after its stem is muted; a routing change fades the stem out of the effect's
//!   input while the effect keeps its state, so its tail rings out too.
//! * Entering the split first *warms up* for a short time: the buses and their EQ copies run
//!   while the output is still the old chain, then the sends take over with a fade. Leaving it
//!   fades the sends back to "all" and drops the split only once everything is neutral.
//! * Without stems (separation off, still running or failed) the routing is ignored and every
//!   slot processes the whole deck signal.

use crate::stems::Stem;
use djcraft_dsp::effects::{FxContext, FxSlot};
use djcraft_dsp::eq::ThreeBandEq;
use djcraft_dsp::filter::DjFilter;

/// FX slots per deck (see [`crate::deck::DECK_FX_SLOTS`]).
pub const SLOTS: usize = crate::deck::DECK_FX_SLOTS;

/// Which stems an FX slot processes: bit `i` is the stem with [`Stem::index`] `i`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StemMask(u8);

impl StemMask {
    /// The whole deck signal (the default).
    pub const ALL: Self = Self(0b1111);

    /// From raw bits; bits above the four stems are dropped and an empty set means all.
    pub fn from_bits(bits: u8) -> Self {
        let b = bits & 0b1111;
        if b == 0 {
            Self::ALL
        } else {
            Self(b)
        }
    }

    /// Raw bits.
    pub fn bits(self) -> u8 {
        self.0
    }

    /// Whether `stem` is in the set.
    pub fn contains(self, stem: Stem) -> bool {
        self.0 & (1 << stem.index()) != 0
    }

    /// Whether this is the whole signal.
    pub fn is_all(self) -> bool {
        self == Self::ALL
    }
}

impl Default for StemMask {
    fn default() -> Self {
        Self::ALL
    }
}

/// Stem effect state published to the UI.
#[derive(Debug)]
pub struct StemFxState {
    /// Routing bits per FX slot (see [`StemMask`]).
    pub routing: [std::sync::atomic::AtomicU8; SLOTS],
    /// Filter knob per stem (−1..1, 0 = off).
    pub filter: [crate::state::AtomicF32; 4],
    /// The deck is rendering the stems apart right now (stems exist and an effect is wanted).
    pub engaged: std::sync::atomic::AtomicBool,
}

impl Default for StemFxState {
    fn default() -> Self {
        Self {
            routing: std::array::from_fn(|_| std::sync::atomic::AtomicU8::new(StemMask::ALL.bits())),
            filter: std::array::from_fn(|_| crate::state::AtomicF32::new(0.0)),
            engaged: Default::default(),
        }
    }
}

/// What the deck renders this block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// The old path: one sum, one chain.
    Off,
    /// Stem buses run alongside, output unchanged, until the copies are warm.
    Warm,
    /// The output is the sum of the processed buses.
    On,
}

/// Frames the buses run before they take over (EQ and filter copies settle).
const WARM_FRAMES: usize = 2048;
/// Distance at which a smoothed value snaps to its target.
const SNAP: f32 = 1e-5;
/// Sum of sends below which the attribution weights of the last block are kept.
const MIN_SEND: f32 = 1e-4;

/// Audio-thread side of the stem effects.
#[derive(Debug, Clone)]
pub struct StemFx {
    routing: [StemMask; SLOTS],
    filter_pos: [f32; 4],
    mode: Mode,
    warm_left: usize,
    /// Smoothed send per slot and stem, and its value at the start of the block.
    send: [[f32; 4]; SLOTS],
    send_start: [[f32; 4]; SLOTS],
    /// Share of a slot's effect attached to each stem (last block's, for tails).
    weights: [[f32; 4]; SLOTS],
    /// Smoothed wet amount of each stem filter.
    wet: [f32; 4],
    wet_start: [f32; 4],
    coeff: f32,
    stem_filter: [DjFilter; 4],
    eq: [ThreeBandEq; 4],
    strip_filter: [DjFilter; 4],
    /// The four stem buses (interleaved stereo, gains applied).
    pub(crate) bus: [Vec<f32>; 4],
    x: Vec<f32>,
    y: Vec<f32>,
    capacity: usize,
}

impl StemFx {
    /// Stem effects for blocks of up to `max_block_frames`.
    pub fn new(sample_rate: u32, max_block_frames: usize) -> Self {
        let sr = sample_rate as f32;
        let n = max_block_frames.max(1) * 2;
        let tau = 0.015 * sample_rate.max(1) as f32;
        Self {
            routing: [StemMask::ALL; SLOTS],
            filter_pos: [0.0; 4],
            mode: Mode::Off,
            warm_left: 0,
            send: [[1.0; 4]; SLOTS],
            send_start: [[1.0; 4]; SLOTS],
            weights: [[0.25; 4]; SLOTS],
            wet: [0.0; 4],
            wet_start: [0.0; 4],
            coeff: (-1.0 / tau).exp(),
            stem_filter: std::array::from_fn(|_| DjFilter::new(sr)),
            eq: std::array::from_fn(|_| ThreeBandEq::new(sr)),
            strip_filter: std::array::from_fn(|_| DjFilter::new(sr)),
            bus: std::array::from_fn(|_| vec![0.0; n]),
            x: vec![0.0; n],
            y: vec![0.0; n],
            capacity: max_block_frames.max(1),
        }
    }

    /// Address and capacity of every buffer the audio path writes (tests: they must not move).
    #[cfg(test)]
    pub(crate) fn buffer_signature(&self) -> Vec<(usize, usize)> {
        let all = self.bus.iter().chain([&self.x, &self.y]);
        all.map(|v| (v.as_ptr() as usize, v.capacity())).collect()
    }

    /// Largest block the buses hold (frames).
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    // ---- controls ----

    /// Route FX slot `slot` to `mask` (out-of-range slots are ignored).
    pub fn set_routing(&mut self, slot: usize, mask: StemMask) {
        if let Some(r) = self.routing.get_mut(slot) {
            *r = mask;
        }
    }

    /// Stem filter knob (−1..1; the centre is off).
    pub fn set_filter(&mut self, stem: Stem, pos: f32) {
        let i = stem.index();
        self.filter_pos[i] = if pos.is_finite() { pos.clamp(-1.0, 1.0) } else { 0.0 };
        // The filter keeps its last audible position while it fades out after the knob
        // returns to the centre.
        if Self::filter_engaged(self.filter_pos[i]) {
            self.stem_filter[i].set_position(self.filter_pos[i]);
        }
    }

    /// Routing back to "all" and filters off, without touching mutes or fader levels.
    pub fn reset(&mut self) {
        self.routing = [StemMask::ALL; SLOTS];
        self.filter_pos = [0.0; 4];
    }

    /// New track: controls reset and the split dropped.
    pub fn reset_for_new_track(&mut self) {
        self.reset();
        self.fall_back();
        for i in 0..4 {
            self.eq[i].reset();
            self.strip_filter[i].reset();
        }
    }

    /// Deck EQ gains (copies on the buses follow the deck).
    pub fn set_eq(&mut self, low: f32, mid: f32, high: f32) {
        for e in self.eq.iter_mut() {
            e.set_gains_db(low, mid, high);
        }
    }

    /// Deck DJ filter knob (copies on the buses follow the deck).
    pub fn set_deck_filter(&mut self, pos: f32) {
        for f in self.strip_filter.iter_mut() {
            f.set_position(pos);
        }
    }

    /// Routing of `slot` as set.
    pub fn routing(&self, slot: usize) -> StemMask {
        self.routing.get(slot).copied().unwrap_or(StemMask::ALL)
    }

    /// Filter knob of `stem` as set.
    pub fn filter(&self, stem: Stem) -> f32 {
        self.filter_pos[stem.index()]
    }

    /// Current mode.
    pub fn mode(&self) -> Mode {
        self.mode
    }

    fn filter_engaged(pos: f32) -> bool {
        pos.abs() >= DjFilter::DEAD_ZONE
    }

    fn wanted(&self) -> bool {
        self.routing.iter().any(|m| !m.is_all()) || self.filter_pos.iter().any(|p| Self::filter_engaged(*p))
    }

    fn settled(&self) -> bool {
        self.send.iter().all(|s| *s == [1.0; 4]) && self.wet == [0.0; 4]
    }

    /// Whole-signal state: sends at unity, filters off, no split.
    fn fall_back(&mut self) {
        self.mode = Mode::Off;
        self.warm_left = 0;
        self.send = [[1.0; 4]; SLOTS];
        self.send_start = [[1.0; 4]; SLOTS];
        self.weights = [[0.25; 4]; SLOTS];
        self.wet = [0.0; 4];
        self.wet_start = [0.0; 4];
        for f in self.stem_filter.iter_mut() {
            f.reset();
        }
    }

    /// Advance the state machine and the smoothers by `frames`. `lanes_ready` says the time
    /// stretcher's lanes may take over. Returns the mode to render.
    pub fn begin_block(&mut self, frames: usize, has_stems: bool, lanes_ready: bool) -> Mode {
        if !has_stems || frames > self.capacity {
            // No stems (or an oversized block): the routing falls back to the whole signal.
            if self.mode != Mode::Off {
                self.fall_back();
            }
            return Mode::Off;
        }
        let wanted = self.wanted();
        match self.mode {
            Mode::Off => {
                if wanted {
                    self.mode = Mode::Warm;
                    self.warm_left = WARM_FRAMES;
                }
            }
            Mode::Warm => {
                if !wanted {
                    self.fall_back();
                } else {
                    // The countdown starts once the stretcher's lanes agree with its output.
                    if lanes_ready {
                        self.warm_left = self.warm_left.saturating_sub(frames);
                    }
                    if self.warm_left == 0 && lanes_ready {
                        self.mode = Mode::On;
                    }
                }
            }
            Mode::On => {}
        }
        if self.mode == Mode::On {
            self.send_start = self.send;
            self.wet_start = self.wet;
            let decay = self.coeff.powi(frames.min(i32::MAX as usize) as i32);
            for k in 0..SLOTS {
                for s in 0..4 {
                    let t = if self.routing[k].0 & (1 << s) != 0 { 1.0 } else { 0.0 };
                    let c = &mut self.send[k][s];
                    *c = t + (*c - t) * decay;
                    if (*c - t).abs() < SNAP {
                        *c = t;
                    }
                }
            }
            for s in 0..4 {
                let t = if Self::filter_engaged(self.filter_pos[s]) { 1.0 } else { 0.0 };
                let c = &mut self.wet[s];
                *c = t + (*c - t) * decay;
                if (*c - t).abs() < SNAP {
                    *c = t;
                }
            }
            if !wanted && self.settled() {
                self.fall_back();
            }
        }
        self.mode
    }

    /// Publish to the shared state.
    pub fn publish(&self, st: &StemFxState) {
        use std::sync::atomic::Ordering;
        for (a, m) in st.routing.iter().zip(self.routing) {
            a.store(m.bits(), Ordering::Relaxed);
        }
        for (a, p) in st.filter.iter().zip(self.filter_pos) {
            a.set(p);
        }
        st.engaged.store(self.mode != Mode::Off, Ordering::Relaxed);
    }

    /// Sum of the buses into `out`.
    pub(crate) fn sum_into(&self, out: &mut [f32]) {
        let [a, b, c, d] = &self.bus;
        for (i, o) in out.iter_mut().enumerate() {
            *o = a[i] + b[i] + c[i] + d[i];
        }
    }

    /// Run the buses through the strip and the FX slots.
    ///
    /// `out` already holds the deck sum after the deck EQ and filter (the old chain's input).
    /// While warming, the slots run on it as before and the buses only warm up their copies;
    /// when on, the slots run on the sends and `out` becomes the sum of the buses.
    pub fn process(&mut self, out: &mut [f32], gain: f32, fx: &mut [FxSlot], ctx: &FxContext) {
        let frames = out.len() / 2;
        let n = frames * 2;
        let on = self.mode == Mode::On;
        for s in 0..4 {
            let bus = &mut self.bus[s][..n];
            if (gain - 1.0).abs() > 1e-6 {
                bus.iter_mut().for_each(|v| *v *= gain);
            }
            if on {
                Self::stem_filter_block(
                    &mut self.stem_filter[s],
                    &mut self.y[..n],
                    bus,
                    self.wet_start[s],
                    self.wet[s],
                    frames,
                );
            }
            self.eq[s].process(bus);
            self.strip_filter[s].process(bus);
        }
        if !on {
            for f in fx.iter_mut() {
                f.process(out, ctx);
            }
            return;
        }
        let inv = 1.0 / frames.max(1) as f32;
        for (k, slot) in fx.iter_mut().enumerate().take(SLOTS) {
            if !slot.enabled() {
                continue;
            }
            let (a0, a1) = (self.send_start[k], self.send[k]);
            let at = |t: f32| -> [f32; 4] { std::array::from_fn(|s| a0[s] + (a1[s] - a0[s]) * t) };
            // x = Σ send · bus
            for i in 0..frames {
                let a = at((i + 1) as f32 * inv);
                for ch in 0..2 {
                    let j = i * 2 + ch;
                    self.x[j] = a[0] * self.bus[0][j]
                        + a[1] * self.bus[1][j]
                        + a[2] * self.bus[2][j]
                        + a[3] * self.bus[3][j];
                }
            }
            self.y[..n].copy_from_slice(&self.x[..n]);
            slot.process(&mut self.y[..n], ctx);
            // Attach the effect (y − x) to the stems in proportion to their sends.
            let mut w = self.weights[k];
            for i in 0..frames {
                let a = at((i + 1) as f32 * inv);
                let sum: f32 = a.iter().sum();
                if sum > MIN_SEND {
                    w = std::array::from_fn(|s| a[s] / sum);
                }
                for ch in 0..2 {
                    let j = i * 2 + ch;
                    let d = self.y[j] - self.x[j];
                    for s in 0..4 {
                        if w[s] != 0.0 {
                            self.bus[s][j] += w[s] * d;
                        }
                    }
                }
            }
            self.weights[k] = w;
        }
        self.sum_into(out);
    }

    /// `bus = dry + wet(t) · (filtered − dry)`, with the filter fed only while it is audible.
    fn stem_filter_block(
        filter: &mut DjFilter,
        scratch: &mut [f32],
        bus: &mut [f32],
        wet0: f32,
        wet1: f32,
        frames: usize,
    ) {
        if wet0 == 0.0 && wet1 == 0.0 {
            return;
        }
        scratch[..bus.len()].copy_from_slice(bus);
        filter.process(&mut scratch[..bus.len()]);
        let inv = 1.0 / frames.max(1) as f32;
        for i in 0..frames {
            let w = wet0 + (wet1 - wet0) * (i + 1) as f32 * inv;
            for ch in 0..2 {
                let j = i * 2 + ch;
                bus[j] += w * (scratch[j] - bus[j]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_mask_means_all_and_extra_bits_are_dropped() {
        assert!(StemMask::from_bits(0).is_all());
        assert_eq!(StemMask::from_bits(0b1_0001).bits(), 0b0001);
        assert!(StemMask::from_bits(0b0100).contains(Stem::Bass));
        assert!(!StemMask::from_bits(0b0100).contains(Stem::Vocals));
    }

    #[test]
    fn nothing_wanted_stays_off_and_no_stems_falls_back() {
        let mut f = StemFx::new(48_000, 512);
        assert_eq!(f.begin_block(256, true, true), Mode::Off);
        f.set_routing(0, StemMask::from_bits(0b0001));
        assert_eq!(f.begin_block(256, false, true), Mode::Off, "no stems: whole signal");
        assert_eq!(f.begin_block(256, true, true), Mode::Warm);
        for _ in 0..20 {
            f.begin_block(256, true, true);
        }
        assert_eq!(f.mode(), Mode::On);
        assert_eq!(f.begin_block(256, false, true), Mode::Off, "stems vanish: back to the whole signal");
        // Back to wanting nothing: the sends fade home, then the split is dropped.
        f.reset();
        assert_eq!(f.begin_block(256, true, true), Mode::Off);
    }
}
