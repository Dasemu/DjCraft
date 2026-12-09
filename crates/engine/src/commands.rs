//! Messages from the UI/controller side to the audio thread.

use crate::track::Track;
use djcraft_dsp::effects::FxKind;
use djcraft_dsp::plugin::PluginEffect;
use djcraft_dsp::util::CrossfaderCurve;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// Deck index (0-based). The engine has [`crate::engine::NUM_DECKS`] decks.
pub type DeckId = usize;

/// Where an effect slot lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FxTarget {
    /// Per-deck effect chain.
    Deck(DeckId),
    /// Master bus effect chain.
    Master,
}

/// Commands understood by the engine. All variants are `Send` and cheap to move.
#[derive(Debug)]
pub enum Command {
    // ---- transport -------------------------------------------------------
    /// Load a track into a deck (replaces the current one, stops playback).
    LoadTrack(DeckId, Arc<Track>),
    /// Remove the track from a deck.
    Eject(DeckId),
    /// Start playback.
    Play(DeckId),
    /// Pause playback (keeps position).
    Pause(DeckId),
    /// Toggle play/pause.
    TogglePlay(DeckId),
    /// Jump to the main cue point and stop (or set the cue when paused elsewhere).
    Cue(DeckId),
    /// "Cue" button pressed while paused: preview from cue while held.
    CuePreview(DeckId, bool),
    /// Jump to the main cue point and start playing (CUP / stutter).
    CuePlay(DeckId),
    /// Seek to an absolute frame.
    Seek(DeckId, f64),
    /// Seek to a fraction of the track (0.0..1.0).
    SeekFraction(DeckId, f64),
    /// Nudge position by frames (beat jump etc.).
    SeekRelative(DeckId, f64),
    /// Beat jump by N beats (negative = backwards).
    BeatJump(DeckId, i32),

    // ---- tempo / pitch ---------------------------------------------------
    /// Set the tempo slider as a ratio (1.0 = original speed).
    SetTempo(DeckId, f64),
    /// Reset tempo to 1.0.
    ResetTempo(DeckId),
    /// Enable/disable key lock (master tempo).
    SetKeyLock(DeckId, bool),
    /// Pitch (key) shift in semitones, independent of tempo when key lock is on.
    SetPitchSemitones(DeckId, f32),
    /// Temporary tempo bend (pitch bend +/−), as a ratio multiplier; 1.0 = none.
    SetBend(DeckId, f64),
    /// Scratch mode: `true` when the jog wheel is touched (platter stopped).
    SetScratching(DeckId, bool),
    /// Scratch velocity (frames per output frame) while scratching.
    ScratchVelocity(DeckId, f64),
    /// Reverse playback.
    SetReverse(DeckId, bool),
    /// Slip mode: the hidden playhead keeps running during loops/scratch.
    SetSlip(DeckId, bool),
    /// Sync this deck's tempo (and phase) to the master deck.
    Sync(DeckId),
    /// Make this deck the sync master.
    SetMaster(DeckId),
    /// Align phase to the master deck without changing tempo.
    PhaseAlign(DeckId),
    // ---- variable-tempo beat grids ----
    /// Replace the deck's beat grid with one built off the audio thread (grid edits, re-analysis;
    /// `None` removes it). The previous grid comes back through the grid garbage queue.
    SetGrid(DeckId, Option<Arc<djcraft_analysis::TempoMap>>),

    // ---- cues / loops ----------------------------------------------------
    /// Set the main cue point at the current position.
    SetCueHere(DeckId),
    /// Set hot cue `n` at the current position (if empty) or jump to it.
    HotCue(DeckId, usize),
    /// Delete hot cue `n`.
    DeleteHotCue(DeckId, usize),
    /// Set hot cue `n` to a specific frame (e.g. loading from the library).
    SetHotCue(DeckId, usize, f64),
    /// Set the main cue point to a frame.
    SetCue(DeckId, f64),
    /// Loop in at the current position.
    LoopIn(DeckId),
    /// Loop out at the current position and activate the loop.
    LoopOut(DeckId),
    /// Toggle an auto loop of `beats` beats (quantised to the grid).
    AutoLoop(DeckId, f64),
    /// Halve the current loop.
    LoopHalve(DeckId),
    /// Double the current loop.
    LoopDouble(DeckId),
    /// Exit the loop (or re-enter the last loop when inactive).
    Reloop(DeckId),
    /// Exit loop.
    LoopExit(DeckId),
    /// Enable/disable quantise for cues and loops.
    SetQuantize(DeckId, bool),

    // ---- performance pads ------------------------------------------------
    /// Recall a saved loop `(start, end)` in frames: activate it, jumping in
    /// (phase-preserving when quantised) if the playhead is outside. Recalling the
    /// loop that is already active exits it.
    RecallLoop(DeckId, f64, f64),
    /// Loop roll pressed: temporary loop of N beats with a hidden playhead.
    LoopRoll(DeckId, f64),
    /// Loop roll released: resume where playback would have been.
    LoopRollRelease(DeckId),
    /// Slicer: jump to slice `n` (0..8) of the current 8-beat window.
    SliceJump(DeckId, usize),
    /// Key cue: re-trigger hot cue `n` with a temporary key shift (semitones,
    /// key lock forced on).
    KeyCue(DeckId, usize, f32),
    /// Leave key cue: restore the deck's own key shift / key lock.
    KeyCueEnd(DeckId),

    // ---- mixer -----------------------------------------------------------
    /// Channel trim/gain in dB.
    SetGain(DeckId, f32),
    /// Channel fader 0..1.
    SetVolume(DeckId, f32),
    /// 3-band EQ in dB (low, mid, high).
    SetEq(DeckId, f32, f32, f32),
    /// DJ filter knob −1..1.
    SetFilter(DeckId, f32),
    /// Headphone cue (PFL) on/off.
    SetPfl(DeckId, bool),
    /// Crossfader position 0..1.
    SetCrossfader(f32),
    /// Crossfader curve.
    SetCrossfaderCurve(CrossfaderCurve),
    /// Which side of the crossfader a deck is assigned to (−1 left, 0 thru, 1 right).
    SetCrossfaderAssign(DeckId, i8),
    /// Master volume 0..1.
    SetMasterVolume(f32),
    /// Headphone volume 0..1.
    SetHeadphoneVolume(f32),
    /// Headphone cue/master mix 0..1 (0 = cue only, 1 = master only).
    SetHeadphoneMix(f32),
    /// Enable/disable master limiter.
    SetLimiter(bool),

    // ---- effects ---------------------------------------------------------
    /// Select the algorithm in a slot.
    FxSelect(FxTarget, usize, FxKind),
    /// Enable/disable a slot.
    FxEnable(FxTarget, usize, bool),
    /// Set a slot's macro parameter.
    FxParam(FxTarget, usize, usize, f32),
    /// Set a slot's dry/wet.
    FxMix(FxTarget, usize, f32),

    // ---- hosted plugins (CLAP) -------------------------------------------
    /// Put a hosted plugin, created and activated off the audio thread, in an effect slot. It
    /// replaces the built-in effect until unloaded; the previous plugin (if any) comes back through
    /// [`crate::EngineHandle::collect_plugin_garbage`].
    FxLoadPlugin(FxTarget, usize, Box<dyn PluginEffect>),
    /// Remove a slot's hosted plugin (it comes back through the plugin garbage queue); the slot
    /// returns to its built-in effect.
    FxUnloadPlugin(FxTarget, usize),
    /// Set a hosted plugin's parameter (the plugin's own id and value).
    FxPluginParam(FxTarget, usize, u32, f64),
    /// Clear a slot's plugin failure (after an error) and run the plugin again.
    FxPluginRetry(FxTarget, usize),

    // ---- sampler ---------------------------------------------------------
    /// Load a sample into a pad.
    SamplerLoad(usize, Arc<Track>),
    /// Trigger a pad (retrigger from start).
    SamplerTrigger(usize),
    /// Stop a pad.
    SamplerStop(usize),
    /// Pad volume 0..1.
    SamplerVolume(usize, f32),
    /// Pad loop on/off.
    SamplerLoop(usize, bool),
    /// Sampler master volume.
    SamplerMasterVolume(f32),

    // ---- recording -------------------------------------------------------
    /// Start/stop tapping the master bus into the recorder ring.
    SetRecording(bool),

    // ---- broadcasting ----------------------------------------------------
    /// Start/stop tapping the master bus into the broadcast ring (independent
    /// of recording; both may run at once).
    SetBroadcasting(bool),
    // ---- DVS / inputs ----
    /// Set a deck's DVS mode.
    SetDvsMode(DeckId, crate::dvs::DvsMode),
    /// Cycle a deck's DVS mode (Off → Relative → Through → Off).
    CycleDvsMode(DeckId),
    /// Timecode, input routing and pitch settings for a deck.
    SetDvsConfig(DeckId, crate::dvs::DvsDeckConfig),

    // ---- stems ----
    /// Stem fader gain 0..1.
    SetStemGain(DeckId, crate::stems::Stem, f32),
    /// Mute a stem.
    SetStemMute(DeckId, crate::stems::Stem, bool),
    /// Solo a stem (any solo silences the stems that are not soloed).
    SetStemSolo(DeckId, crate::stems::Stem, bool),
    /// Acapella / instrumental toggles and reset.
    StemShortcut(DeckId, crate::stems::StemShortcut),
    // ---- per-stem effects ----
    /// Route an FX slot to a set of stems (bit `i` = stem index `i`; 0 or 15 = the whole signal).
    SetStemFxRouting(DeckId, u8, u8),
    /// Filter knob on one stem (−1..1; 0 = off).
    SetStemFilter(DeckId, crate::stems::Stem, f32),
    /// Routing back to "all" and stem filters off.
    ResetStemFx(DeckId),

    // ---- misc ------------------------------------------------------------
    /// Stop everything (panic button).
    StopAll,
}
