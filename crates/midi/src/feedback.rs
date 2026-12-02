//! Feedback engine: turns an application-state snapshot into the minimal stream
//! of MIDI messages that keeps controller LEDs and meters in sync.
//!
//! Pure and engine-agnostic: the application fills a [`FeedbackSnapshot`] each
//! frame and sends whatever [`FeedbackEngine::update`] returns.

use crate::mapping::{Mapping, OutputMap, OutputState};
use crate::output::OutMsg;

/// Minimum interval between updates of continuous (VU) outputs, ~30 Hz.
pub const VU_INTERVAL: f64 = 1.0 / 30.0;
/// Remaining seconds at which the end warning starts blinking.
pub const END_WARNING_SECS: f64 = 30.0;
/// Remaining seconds below which the end warning blinks faster.
pub const END_WARNING_FAST_SECS: f64 = 10.0;
/// Beat phase (0..1) below which the beat LED is lit.
pub const BEAT_FLASH_PHASE: f32 = 0.2;
/// Floor of the VU scale in dB (level at or below this reads as silence).
pub const VU_FLOOR_DB: f32 = -48.0;

/// Per-deck state mirrored to the controller.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DeckSnapshot {
    /// A track is loaded.
    pub loaded: bool,
    /// Playing.
    pub playing: bool,
    /// Parked on the cue point.
    pub at_cue: bool,
    /// Cue button held and previewing.
    pub cue_preview: bool,
    /// Synced to the master.
    pub synced: bool,
    /// Sync master.
    pub master: bool,
    /// Key lock.
    pub keylock: bool,
    /// Slip.
    pub slip: bool,
    /// Quantise.
    pub quantize: bool,
    /// Headphone cue.
    pub pfl: bool,
    /// Loop active.
    pub loop_active: bool,
    /// Which hot cues are set.
    pub hot_cues: [bool; 8],
    /// Which FX slots are enabled.
    pub fx_enabled: [bool; 3],
    /// Seconds until the end of the track (infinite if unknown).
    pub remaining_secs: f64,
    /// Position within the current beat, 0..1.
    pub beat_phase: f32,
    /// Channel peak level, linear 0..1.
    pub level: f32,
}

/// Whole-application snapshot.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FeedbackSnapshot {
    /// Decks.
    pub decks: Vec<DeckSnapshot>,
    /// Master peak level, linear.
    pub master_level: f32,
    /// Recording.
    pub recording: bool,
    /// Which sampler pads are playing.
    pub pads_playing: Vec<bool>,
    /// Shift held.
    pub shift: bool,
}

/// Map a linear level to 0..1 on a dB scale ([`VU_FLOOR_DB`]..0 dB).
pub fn level_to_unit(level: f32) -> f32 {
    if level <= 0.0 || !level.is_finite() {
        return 0.0;
    }
    ((20.0 * level.log10() - VU_FLOOR_DB) / -VU_FLOOR_DB).clamp(0.0, 1.0)
}

/// Blink phase: true during the "on" half of a blink of `hz` flashes per second.
pub fn blink(now: f64, hz: f64) -> bool {
    (now * hz * 2.0).floor() as i64 % 2 == 0
}

/// What an application state currently shows, independent of the controller protocol.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum StateValue {
    /// An on/off indicator.
    Lit(bool),
    /// A continuous level on the 0..1 dB scale of [`level_to_unit`].
    Level(f32),
}

/// Evaluate `state` for a deck (1-based, defaults to deck 1) and `index` (1-based, defaults to 1)
/// against a snapshot. Shared by every feedback transport (MIDI, HID) so they agree on what
/// "lit" means, including blinking (`now` is in seconds from any epoch).
pub fn state_value(
    state: OutputState,
    deck: Option<usize>,
    index: Option<usize>,
    snap: &FeedbackSnapshot,
    now: f64,
) -> StateValue {
    let deck = snap.decks.get(deck.unwrap_or(1).saturating_sub(1));
    let idx = index.unwrap_or(1).saturating_sub(1);
    let d = |f: fn(&DeckSnapshot) -> bool| deck.map(f).unwrap_or(false);
    let lit = match state {
        OutputState::Playing => d(|d| d.playing),
        OutputState::Cue => match deck {
            Some(d) if d.cue_preview => blink(now, 4.0),
            Some(d) => d.at_cue,
            None => false,
        },
        OutputState::Sync => d(|d| d.synced),
        OutputState::Master => d(|d| d.master),
        OutputState::Keylock => d(|d| d.keylock),
        OutputState::Slip => d(|d| d.slip),
        OutputState::Quantize => d(|d| d.quantize),
        OutputState::Pfl => d(|d| d.pfl),
        OutputState::LoopActive => d(|d| d.loop_active),
        OutputState::HotCue => deck.and_then(|d| d.hot_cues.get(idx).copied()).unwrap_or(false),
        OutputState::FxEnabled => deck.and_then(|d| d.fx_enabled.get(idx).copied()).unwrap_or(false),
        OutputState::Loaded => d(|d| d.loaded),
        OutputState::EndWarning => match deck {
            Some(d) if d.playing && d.remaining_secs < END_WARNING_SECS => {
                let hz = if d.remaining_secs < END_WARNING_FAST_SECS { 4.0 } else { 2.0 };
                blink(now, hz)
            }
            _ => false,
        },
        OutputState::Beat => match deck {
            Some(d) => d.playing && d.beat_phase < BEAT_FLASH_PHASE,
            None => false,
        },
        OutputState::Vu => return StateValue::Level(level_to_unit(deck.map(|d| d.level).unwrap_or(0.0))),
        OutputState::VuMaster => return StateValue::Level(level_to_unit(snap.master_level)),
        OutputState::Recording => snap.recording,
        OutputState::SamplerPad => snap.pads_playing.get(idx).copied().unwrap_or(false),
        OutputState::Shift => snap.shift,
    };
    StateValue::Lit(lit)
}

/// Computes outputs and diffs them against what the controller already shows.
#[derive(Debug, Default)]
pub struct FeedbackEngine {
    outputs: Vec<OutputMap>,
    last: Vec<Option<u8>>,
    last_vu: Option<f64>,
    test: bool,
}

impl FeedbackEngine {
    /// Build for a mapping. The first [`update`](Self::update) is a full refresh.
    pub fn new(mapping: &Mapping) -> Self {
        let mut e = Self::default();
        e.set_outputs(&mapping.outputs);
        e
    }

    /// Currently configured outputs.
    pub fn outputs(&self) -> &[OutputMap] {
        &self.outputs
    }

    /// Replace the outputs; the next update re-sends everything.
    pub fn set_outputs(&mut self, outputs: &[OutputMap]) {
        self.outputs = outputs.to_vec();
        self.refresh();
    }

    /// Forget what the controller shows (use on connect): the next update is a full refresh.
    pub fn refresh(&mut self) {
        self.last = vec![None; self.outputs.len()];
        self.last_vu = None;
    }

    /// Light every mapped output (`true`) or return to normal (`false`).
    pub fn set_test(&mut self, on: bool) {
        self.test = on;
    }

    /// Messages to send right after connecting (raw `[[init]]` entries).
    pub fn init_messages(mapping: &Mapping) -> Vec<OutMsg> {
        mapping.init.iter().filter_map(|m| m.bytes()).collect()
    }

    /// Messages to send on disconnect/exit: every output off, then raw `[[shutdown]]` entries.
    pub fn all_off_messages(mapping: &Mapping) -> Vec<OutMsg> {
        let mut v: Vec<OutMsg> = mapping
            .outputs
            .iter()
            .filter_map(|o| {
                let value = if o.state.is_level() { o.min.unwrap_or(0) } else { o.off };
                Some([o.status()?, o.number & 0x7F, value & 0x7F])
            })
            .collect();
        v.extend(mapping.shutdown.iter().filter_map(|m| m.bytes()));
        v
    }

    fn desired(&self, o: &OutputMap, snap: &FeedbackSnapshot, now: f64) -> u8 {
        if self.test {
            return if o.state.is_level() { o.max.unwrap_or(127) } else { o.on }.min(127);
        }
        match state_value(o.state, o.deck, o.index, snap, now) {
            StateValue::Level(unit) => {
                let (min, max) = (o.min.unwrap_or(0) as f32, o.max.unwrap_or(127) as f32);
                (min + unit * (max - min)).round().clamp(0.0, 127.0) as u8
            }
            StateValue::Lit(lit) => if lit { o.on } else { o.off }.min(127),
        }
    }

    /// Compute the messages for this frame: only outputs whose value changed
    /// (all of them after [`refresh`](Self::refresh)). `now` is in seconds from any epoch.
    pub fn update(&mut self, snap: &FeedbackSnapshot, now: f64) -> Vec<OutMsg> {
        let full = self.last_vu.is_none();
        let vu_due = full
            || now - self.last_vu.unwrap_or(0.0) >= VU_INTERVAL - 1e-9
            || now < self.last_vu.unwrap_or(0.0);
        let mut msgs = Vec::new();
        for i in 0..self.outputs.len() {
            let Some(o) = self.outputs.get(i) else { continue };
            let Some(status) = o.status() else { continue };
            if o.state.is_level() && !vu_due {
                continue;
            }
            let v = self.desired(o, snap, now);
            if let Some(last) = self.last.get_mut(i) {
                if *last != Some(v) {
                    msgs.push([status, o.number & 0x7F, v]);
                    *last = Some(v);
                }
            }
        }
        if vu_due {
            self.last_vu = Some(now);
        }
        msgs
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mapping::{default_mapping, ControlKind, RawOut};

    fn snap() -> FeedbackSnapshot {
        FeedbackSnapshot {
            decks: vec![DeckSnapshot { remaining_secs: f64::INFINITY, ..Default::default() }; 2],
            pads_playing: vec![false; 8],
            ..Default::default()
        }
    }

    fn one(state: OutputState, deck: usize, index: Option<usize>) -> FeedbackEngine {
        let mut m = Mapping::default();
        m.outputs.push(OutputMap::new(state, ControlKind::Note, 3, 10, Some(deck), index));
        FeedbackEngine::new(&m)
    }

    #[test]
    fn full_refresh_then_diff_only() {
        let m = default_mapping();
        let mut e = FeedbackEngine::new(&m);
        let mut s = snap();
        let first = e.update(&s, 0.0);
        assert_eq!(first.len(), m.outputs.len());
        assert!(e.update(&s, 0.01).is_empty());
        // One flip -> exactly one message.
        s.decks[1].playing = true;
        let msgs = e.update(&s, 0.02);
        assert_eq!(msgs, vec![[0x91, 0x0B, 127]]);
        assert!(e.update(&s, 0.03).is_empty());
        s.decks[1].playing = false;
        assert_eq!(e.update(&s, 0.04), vec![[0x91, 0x0B, 0]]);
        // Reconnect: full refresh again.
        e.refresh();
        assert_eq!(e.update(&s, 0.05).len(), m.outputs.len());
        // Mapping change: full refresh.
        e.set_outputs(&m.outputs[..3]);
        assert_eq!(e.update(&s, 0.06).len(), 3);
    }

    #[test]
    fn hot_cue_and_fx_index() {
        let mut e = one(OutputState::HotCue, 2, Some(3));
        let mut s = snap();
        assert_eq!(e.update(&s, 0.0), vec![[0x93, 10, 0]]);
        s.decks[1].hot_cues[2] = true;
        assert_eq!(e.update(&s, 0.1), vec![[0x93, 10, 127]]);
        let mut e = one(OutputState::FxEnabled, 1, Some(2));
        s.decks[0].fx_enabled[1] = true;
        assert_eq!(e.update(&s, 0.0), vec![[0x93, 10, 127]]);
        let mut e = one(OutputState::SamplerPad, 1, Some(2));
        s.pads_playing[1] = true;
        assert_eq!(e.update(&s, 0.0), vec![[0x93, 10, 127]]);
    }

    #[test]
    fn custom_on_off_values_and_cc() {
        let mut m = Mapping::default();
        let mut o = OutputMap::new(OutputState::Shift, ControlKind::Cc, 1, 7, None, None);
        o.on = 100;
        o.off = 5;
        m.outputs.push(o);
        let mut e = FeedbackEngine::new(&m);
        let mut s = snap();
        assert_eq!(e.update(&s, 0.0), vec![[0xB1, 7, 5]]);
        s.shift = true;
        assert_eq!(e.update(&s, 0.1), vec![[0xB1, 7, 100]]);
    }

    #[test]
    fn cue_states_and_blink_timing() {
        let mut e = one(OutputState::Cue, 1, None);
        let mut s = snap();
        s.decks[0].at_cue = true;
        assert_eq!(e.update(&s, 0.0), vec![[0x93, 10, 127]]);
        s.decks[0].at_cue = false;
        assert_eq!(e.update(&s, 0.1), vec![[0x93, 10, 0]]);
        // Blink phases at 4 Hz (125 ms per phase).
        assert!(blink(1.0, 4.0) && !blink(1.125, 4.0) && blink(1.25, 4.0));
    }

    #[test]
    fn preview_blink_emits_on_phase_change() {
        let mut e = one(OutputState::Cue, 1, None);
        let mut s = snap();
        s.decks[0].cue_preview = true;
        let a = e.update(&s, 1.0);
        assert_eq!(a, vec![[0x93, 10, 127]]);
        assert!(e.update(&s, 1.05).is_empty());
        assert_eq!(e.update(&s, 1.13), vec![[0x93, 10, 0]]);
        assert_eq!(e.update(&s, 1.26), vec![[0x93, 10, 127]]);
    }

    #[test]
    fn end_warning_blinks_only_near_end_while_playing() {
        let mut e = one(OutputState::EndWarning, 1, None);
        let mut s = snap();
        s.decks[0].playing = true;
        s.decks[0].remaining_secs = 120.0;
        assert_eq!(e.update(&s, 0.0), vec![[0x93, 10, 0]]);
        s.decks[0].remaining_secs = 20.0; // 2 Hz: 250 ms phases
        assert_eq!(e.update(&s, 0.0), vec![[0x93, 10, 127]]);
        assert_eq!(e.update(&s, 0.26), vec![[0x93, 10, 0]]);
        assert_eq!(e.update(&s, 0.51), vec![[0x93, 10, 127]]);
        s.decks[0].playing = false;
        assert_eq!(e.update(&s, 0.6), vec![[0x93, 10, 0]]);
    }

    #[test]
    fn beat_flashes() {
        let mut e = one(OutputState::Beat, 1, None);
        let mut s = snap();
        s.decks[0].playing = true;
        s.decks[0].beat_phase = 0.05;
        assert_eq!(e.update(&s, 0.0), vec![[0x93, 10, 127]]);
        s.decks[0].beat_phase = 0.5;
        assert_eq!(e.update(&s, 0.1), vec![[0x93, 10, 0]]);
        s.decks[0].beat_phase = 0.01;
        assert_eq!(e.update(&s, 0.6), vec![[0x93, 10, 127]]);
    }

    #[test]
    fn vu_scaling() {
        assert_eq!(level_to_unit(0.0), 0.0);
        assert_eq!(level_to_unit(1.0), 1.0);
        assert!((level_to_unit(0.5) - (1.0 - 6.02 / 48.0)).abs() < 0.01);
        assert_eq!(level_to_unit(0.0001), 0.0);
        let mut m = Mapping::default();
        let mut o = OutputMap::new(OutputState::Vu, ControlKind::Cc, 0, 0x40, Some(1), None);
        o.min = Some(0);
        o.max = Some(8); // LED ring
        m.outputs.push(o);
        let mut e = FeedbackEngine::new(&m);
        let mut s = snap();
        assert_eq!(e.update(&s, 0.0), vec![[0xB0, 0x40, 0]]);
        s.decks[0].level = 1.0;
        assert_eq!(e.update(&s, 0.1), vec![[0xB0, 0x40, 8]]);
        s.decks[0].level = 0.1; // -20 dB -> 28/48*8 = 4.67 -> 5
        assert_eq!(e.update(&s, 0.2), vec![[0xB0, 0x40, 5]]);
    }

    #[test]
    fn vu_master_default_range() {
        let mut m = Mapping::default();
        m.outputs.push(OutputMap::new(OutputState::VuMaster, ControlKind::Cc, 6, 0x10, None, None));
        let mut e = FeedbackEngine::new(&m);
        let mut s = snap();
        s.master_level = 1.0;
        assert_eq!(e.update(&s, 0.0), vec![[0xB6, 0x10, 127]]);
    }

    #[test]
    fn vu_rate_limited_but_booleans_are_not() {
        let mut m = Mapping::default();
        m.outputs.push(OutputMap::new(OutputState::Vu, ControlKind::Cc, 0, 1, Some(1), None));
        m.outputs.push(OutputMap::new(OutputState::Playing, ControlKind::Note, 0, 2, Some(1), None));
        let mut e = FeedbackEngine::new(&m);
        let mut s = snap();
        assert_eq!(e.update(&s, 1.0).len(), 2);
        s.decks[0].level = 1.0;
        s.decks[0].playing = true;
        // 10 ms later: VU held back, play LED immediate.
        assert_eq!(e.update(&s, 1.01), vec![[0x90, 2, 127]]);
        // 40 ms after the last VU update: allowed.
        assert_eq!(e.update(&s, 1.04), vec![[0xB0, 1, 127]]);
        // Over one second of 1 kHz frames at most ~30 VU updates.
        let mut count = 0;
        for i in 0..1000 {
            s.decks[0].level = 0.05 + (i % 7) as f32 * 0.14;
            count += e.update(&s, 2.0 + i as f64 / 1000.0).len();
        }
        assert!((20..=34).contains(&count), "{count}");
    }

    #[test]
    fn missing_deck_is_off() {
        let mut e = one(OutputState::Playing, 4, None);
        assert_eq!(e.update(&snap(), 0.0), vec![[0x93, 10, 0]]);
    }

    #[test]
    fn test_mode_lights_everything() {
        let m = default_mapping();
        let mut e = FeedbackEngine::new(&m);
        let s = snap();
        e.update(&s, 0.0);
        e.set_test(true);
        let on = e.update(&s, 0.1);
        assert_eq!(on.len(), m.outputs.len());
        assert!(on.iter().all(|m| m[2] == 127));
        e.set_test(false);
        let off = e.update(&s, 1.2);
        assert_eq!(off.len(), m.outputs.len());
        assert!(off.iter().all(|m| m[2] == 0));
    }

    #[test]
    fn init_and_all_off_sequences() {
        let mut m = Mapping::default();
        m.init.push(RawOut { kind: ControlKind::Cc, channel: 0, number: 0x10, value: 0x7F });
        m.shutdown.push(RawOut { kind: ControlKind::Note, channel: 2, number: 0x20, value: 0 });
        let mut o = OutputMap::new(OutputState::Vu, ControlKind::Cc, 1, 5, Some(1), None);
        o.min = Some(2);
        m.outputs.push(o);
        let mut p = OutputMap::new(OutputState::Playing, ControlKind::Note, 0, 3, Some(1), None);
        p.off = 1;
        m.outputs.push(p);
        assert_eq!(FeedbackEngine::init_messages(&m), vec![[0xB0, 0x10, 0x7F]]);
        assert_eq!(FeedbackEngine::all_off_messages(&m), vec![[0xB1, 5, 2], [0x90, 3, 1], [0x92, 0x20, 0]]);
    }
}
