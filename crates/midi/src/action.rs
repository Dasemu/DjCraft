//! High-level actions a controller can trigger.

use serde::{Deserialize, Serialize};

/// Something a control can do. Deck indices are 0-based internally (1-based in
/// mapping files).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum Action {
    /// Play/pause toggle.
    Play { deck: usize },
    /// Cue button.
    Cue { deck: usize },
    /// Cue + play.
    CuePlay { deck: usize },
    /// Sync.
    Sync { deck: usize },
    /// Make master.
    Master { deck: usize },
    /// Hot cue pad.
    HotCue { deck: usize, index: usize },
    /// Delete hot cue pad (usually shift + pad).
    DeleteHotCue { deck: usize, index: usize },
    /// Auto loop of N beats.
    AutoLoop { deck: usize, beats: f64 },
    /// Loop in.
    LoopIn { deck: usize },
    /// Loop out.
    LoopOut { deck: usize },
    /// Reloop / exit.
    Reloop { deck: usize },
    /// Halve loop.
    LoopHalve { deck: usize },
    /// Double loop.
    LoopDouble { deck: usize },
    /// Beat jump.
    BeatJump { deck: usize, beats: i32 },
    /// Key lock toggle.
    KeyLock { deck: usize },
    /// Slip toggle.
    Slip { deck: usize },
    /// Quantise toggle.
    Quantize { deck: usize },
    /// Reverse (momentary).
    Reverse { deck: usize },
    /// Tempo fader (absolute 0..1 → −range..+range).
    Tempo { deck: usize },
    /// Reset tempo.
    TempoReset { deck: usize },
    /// Pitch bend up (momentary).
    BendUp { deck: usize },
    /// Pitch bend down (momentary).
    BendDown { deck: usize },
    /// Jog wheel rotation (relative).
    Jog { deck: usize },
    /// Jog wheel touch (scratch on/off).
    JogTouch { deck: usize },
    /// Channel fader.
    Volume { deck: usize },
    /// Trim/gain knob.
    Gain { deck: usize },
    /// EQ low.
    EqLow { deck: usize },
    /// EQ mid.
    EqMid { deck: usize },
    /// EQ high.
    EqHigh { deck: usize },
    /// Filter knob.
    Filter { deck: usize },
    /// Headphone cue toggle.
    Pfl { deck: usize },
    /// Crossfader.
    Crossfader,
    /// Master volume.
    MasterVolume,
    /// Headphone volume.
    HeadphoneVolume,
    /// Headphone mix.
    HeadphoneMix,
    /// FX slot on/off.
    FxEnable { deck: usize, slot: usize },
    /// FX slot parameter knob.
    FxParam { deck: usize, slot: usize, index: usize },
    /// FX slot dry/wet.
    FxMix { deck: usize, slot: usize },
    /// Next effect in slot.
    FxNext { deck: usize, slot: usize },
    /// Sampler pad trigger.
    SamplerPad { index: usize },
    /// Sampler pad stop.
    SamplerStop { index: usize },
    /// Sampler volume.
    SamplerVolume,
    /// Load the highlighted library track to a deck.
    LoadTrack { deck: usize },
    /// Scroll the library (relative encoder or buttons).
    BrowseScroll,
    /// Browse up one row.
    BrowseUp,
    /// Browse down one row.
    BrowseDown,
    /// Toggle recording.
    Record,
    /// Toggle live streaming (connect / disconnect).
    Broadcast,
    /// Shift modifier.
    Shift,
    /// Toggle automix on/off.
    Automix,
    /// Start the next automix transition now.
    AutomixSkip,
    /// Cycle the deck's DVS mode (internal → absolute → relative timecode → input through).
    DvsMode { deck: usize },
    /// Set the deck's DVS mode: 0 internal, 1 absolute, 2 relative, 3 through
    /// (`dvs_internal`, `dvs_absolute`, `dvs_relative`, `dvs_through`).
    DvsModeSet { deck: usize, mode: usize },
    // ---- performance pads ----
    /// Select the pad mode of a deck (0 hot cue, 1 roll, 2 slice, 3 keys, 4 saved loop).
    PadMode { deck: usize, mode: usize },
    /// Cycle to the next pad mode.
    PadModeNext { deck: usize },
    /// Performance pad `index` (0..8); what it does follows the deck's pad mode.
    Pad { deck: usize, index: usize },
    // ---- stems ----
    /// Stem fader (continuous); `stem` 0 vocals, 1 drums, 2 bass, 3 other.
    StemGain { deck: usize, stem: usize },
    /// Toggle a stem's mute.
    StemMute { deck: usize, stem: usize },
    /// Toggle a stem's solo.
    StemSolo { deck: usize, stem: usize },
    /// Toggle acapella (vocals only).
    StemAcapella { deck: usize },
    /// Toggle instrumental (everything but vocals).
    StemInstrumental { deck: usize },
    /// Filter knob on one stem (continuous; the centre is off); `stem` as for `StemGain`.
    StemFilter { deck: usize, stem: usize },
    /// Add or remove a stem from the stems FX slot `slot` (0..3) processes (a button; toggles).
    StemFxRoute { deck: usize, slot: usize, stem: usize },
    /// Every FX slot back to the whole signal and the stem filters off.
    StemFxReset { deck: usize },
    // ---- video decks ----
    /// Video crossfader (used when the video mix is not linked to the audio crossfader).
    VideoCrossfader,
    /// Select the next video transition.
    VideoTransition,
    /// Show or hide the video output window.
    VideoOutput,
    /// Link the video mix to the audio crossfader, or give it its own fader.
    VideoLink,
    /// Show or hide the text overlay on the video output.
    VideoOverlay,
    /// Mapping has no action (placeholder).
    None,
}

impl Action {
    /// Whether this action expects a continuous value (knob/fader) rather than a button.
    pub fn is_continuous(&self) -> bool {
        matches!(
            self,
            Action::Tempo { .. }
                | Action::Jog { .. }
                | Action::Volume { .. }
                | Action::Gain { .. }
                | Action::EqLow { .. }
                | Action::EqMid { .. }
                | Action::EqHigh { .. }
                | Action::Filter { .. }
                | Action::Crossfader
                | Action::MasterVolume
                | Action::HeadphoneVolume
                | Action::HeadphoneMix
                | Action::FxParam { .. }
                | Action::FxMix { .. }
                | Action::SamplerVolume
                | Action::BrowseScroll
                | Action::StemGain { .. }
                | Action::StemFilter { .. }
                | Action::VideoCrossfader
        )
    }

    /// Build an action from the loose fields used in mapping files.
    ///
    /// `deck` and `index` are 1-based in files.
    pub fn parse(
        name: &str,
        deck: Option<usize>,
        index: Option<usize>,
        value: Option<f64>,
    ) -> Option<Action> {
        let d = deck.unwrap_or(1).saturating_sub(1);
        let i = index.unwrap_or(1).saturating_sub(1);
        let slot = index.unwrap_or(1).saturating_sub(1);
        let v = value.unwrap_or(0.0);
        Some(match name.trim().to_ascii_lowercase().as_str() {
            "play" => Action::Play { deck: d },
            "cue" => Action::Cue { deck: d },
            "cue_play" | "cup" => Action::CuePlay { deck: d },
            "sync" => Action::Sync { deck: d },
            "master" => Action::Master { deck: d },
            "hot_cue" | "hotcue" => Action::HotCue { deck: d, index: i },
            "delete_hot_cue" => Action::DeleteHotCue { deck: d, index: i },
            "auto_loop" | "loop" => Action::AutoLoop { deck: d, beats: if v > 0.0 { v } else { 4.0 } },
            "loop_in" => Action::LoopIn { deck: d },
            "loop_out" => Action::LoopOut { deck: d },
            "reloop" => Action::Reloop { deck: d },
            "loop_halve" => Action::LoopHalve { deck: d },
            "loop_double" => Action::LoopDouble { deck: d },
            "beat_jump" => Action::BeatJump { deck: d, beats: if v != 0.0 { v as i32 } else { 4 } },
            "keylock" | "key_lock" => Action::KeyLock { deck: d },
            "slip" => Action::Slip { deck: d },
            "quantize" => Action::Quantize { deck: d },
            "reverse" => Action::Reverse { deck: d },
            "tempo" | "pitch" => Action::Tempo { deck: d },
            "tempo_reset" => Action::TempoReset { deck: d },
            "bend_up" => Action::BendUp { deck: d },
            "bend_down" => Action::BendDown { deck: d },
            "jog" => Action::Jog { deck: d },
            "jog_touch" => Action::JogTouch { deck: d },
            "volume" | "fader" => Action::Volume { deck: d },
            "gain" | "trim" => Action::Gain { deck: d },
            "eq_low" => Action::EqLow { deck: d },
            "eq_mid" => Action::EqMid { deck: d },
            "eq_high" => Action::EqHigh { deck: d },
            "filter" => Action::Filter { deck: d },
            "pfl" | "headphone_cue" => Action::Pfl { deck: d },
            "crossfader" => Action::Crossfader,
            "master_volume" => Action::MasterVolume,
            "headphone_volume" => Action::HeadphoneVolume,
            "headphone_mix" => Action::HeadphoneMix,
            "fx_enable" => Action::FxEnable { deck: d, slot },
            "fx_param" => Action::FxParam { deck: d, slot, index: if v >= 2.0 { 1 } else { 0 } },
            "fx_mix" => Action::FxMix { deck: d, slot },
            "fx_next" => Action::FxNext { deck: d, slot },
            "sampler_pad" | "sampler" => Action::SamplerPad { index: i },
            "sampler_stop" => Action::SamplerStop { index: i },
            "sampler_volume" => Action::SamplerVolume,
            "load" | "load_track" => Action::LoadTrack { deck: d },
            "browse" | "browse_scroll" => Action::BrowseScroll,
            "browse_up" => Action::BrowseUp,
            "browse_down" => Action::BrowseDown,
            "record" => Action::Record,
            "broadcast" | "live" => Action::Broadcast,
            "shift" => Action::Shift,
            "automix" => Action::Automix,
            "automix_skip" => Action::AutomixSkip,
            "dvs_mode" | "dvs" => Action::DvsMode { deck: d },
            // Timecode control (DVS): direct mode buttons.
            "dvs_internal" => Action::DvsModeSet { deck: d, mode: 0 },
            "dvs_absolute" => Action::DvsModeSet { deck: d, mode: 1 },
            "dvs_relative" => Action::DvsModeSet { deck: d, mode: 2 },
            "dvs_through" => Action::DvsModeSet { deck: d, mode: 3 },
            "pad_mode" => Action::PadMode {
                deck: d,
                mode: (v as usize).saturating_sub(1).min(PAD_MODE_NAMES.len() - 1),
            },
            "pad_mode_next" => Action::PadModeNext { deck: d },
            "pad" => Action::Pad { deck: d, index: i },
            other if other.starts_with("pad_mode_") => {
                let mode = PAD_MODE_NAMES.iter().position(|m| other == format!("pad_mode_{m}"))?;
                Action::PadMode { deck: d, mode }
            }
            // ---- stems ----
            "stem_acapella" | "acapella" => Action::StemAcapella { deck: d },
            "stem_instrumental" | "instrumental" => Action::StemInstrumental { deck: d },
            "stem_fx_reset" => Action::StemFxReset { deck: d },
            other if other.starts_with("stem_") => {
                // `stem_gain` / `stem_mute` / `stem_solo` with `index` 1-4, or the
                // stem named in the action (`stem_mute_drums`).
                let rest = &other["stem_".len()..];
                let (kind, stem) = match rest.split_once('_') {
                    Some((k, name)) => (k, STEM_NAMES.iter().position(|n| *n == name)?),
                    None => (rest, i.min(STEM_NAMES.len() - 1)),
                };
                match kind {
                    "gain" => Action::StemGain { deck: d, stem },
                    "mute" => Action::StemMute { deck: d, stem },
                    "solo" => Action::StemSolo { deck: d, stem },
                    "filter" => Action::StemFilter { deck: d, stem },
                    // `stem_fx_<stem>` with `index` = the FX slot (1-3).
                    "fx" if rest.contains('_') => Action::StemFxRoute { deck: d, slot, stem },
                    _ => return None,
                }
            }
            "video_crossfader" => Action::VideoCrossfader,
            "video_transition" => Action::VideoTransition,
            "video_output" => Action::VideoOutput,
            "video_link" => Action::VideoLink,
            "video_overlay" => Action::VideoOverlay,
            "none" => Action::None,
            _ => return None,
        })
    }

    /// Human readable label.
    pub fn label(&self) -> String {
        format!("{self:?}")
    }
}

/// Pad mode names as used in mapping files (`pad_mode_<name>`), in mode order.
pub const PAD_MODE_NAMES: [&str; 5] = ["hot_cue", "roll", "slice", "keys", "saved_loop"];

/// Stem names as used in mapping files (`stem_mute_<name>`), in stem order.
pub const STEM_NAMES: [&str; 4] = ["vocals", "drums", "bass", "other"];

/// An action together with the value that triggered it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ControlEvent {
    /// The action.
    pub action: Action,
    /// For continuous controls: absolute value in `0.0..=1.0`, or a signed delta
    /// for relative encoders / jogs. For buttons: 1.0 on press, 0.0 on release.
    pub value: f32,
    /// Whether this is a relative (delta) value.
    pub relative: bool,
    /// Button pressed (true) or released (false). Always `true` for knobs.
    pub pressed: bool,
    /// Shift was held.
    pub shift: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn broadcast_action_parses() {
        assert_eq!(Action::parse("broadcast", None, None, None), Some(Action::Broadcast));
        assert_eq!(Action::parse("LIVE", None, None, None), Some(Action::Broadcast));
        assert!(!Action::Broadcast.is_continuous());
    }

    #[test]
    fn video_actions_parse() {
        assert_eq!(Action::parse("video_crossfader", None, None, None), Some(Action::VideoCrossfader));
        assert!(Action::VideoCrossfader.is_continuous());
        for (name, a) in [
            ("video_transition", Action::VideoTransition),
            ("video_output", Action::VideoOutput),
            ("video_link", Action::VideoLink),
            ("video_overlay", Action::VideoOverlay),
        ] {
            assert_eq!(Action::parse(name, None, None, None), Some(a));
            assert!(!a.is_continuous());
        }
    }

    #[test]
    fn parses_pad_actions() {
        assert_eq!(Action::parse("pad", Some(2), Some(3), None), Some(Action::Pad { deck: 1, index: 2 }));
        assert_eq!(
            Action::parse("pad_mode", Some(1), None, Some(2.0)),
            Some(Action::PadMode { deck: 0, mode: 1 })
        );
        // Out-of-range mode values are clamped, missing ones select hot cues.
        assert_eq!(
            Action::parse("pad_mode", Some(1), None, Some(99.0)),
            Some(Action::PadMode { deck: 0, mode: 4 })
        );
        assert_eq!(
            Action::parse("pad_mode", Some(1), None, None),
            Some(Action::PadMode { deck: 0, mode: 0 })
        );
        assert_eq!(
            Action::parse("pad_mode_slice", Some(2), None, None),
            Some(Action::PadMode { deck: 1, mode: 2 })
        );
        assert_eq!(Action::parse("pad_mode_bogus", Some(2), None, None), None);
        assert_eq!(
            Action::parse("pad_mode_next", Some(4), None, None),
            Some(Action::PadModeNext { deck: 3 })
        );
        // The existing hot cue action is unchanged.
        assert_eq!(
            Action::parse("hot_cue", Some(1), Some(1), None),
            Some(Action::HotCue { deck: 0, index: 0 })
        );
    }

    #[test]
    fn parses_stem_effect_actions() {
        assert_eq!(
            Action::parse("stem_filter_bass", Some(2), None, None),
            Some(Action::StemFilter { deck: 1, stem: 2 })
        );
        assert_eq!(
            Action::parse("stem_fx_vocals", Some(1), Some(2), None),
            Some(Action::StemFxRoute { deck: 0, slot: 1, stem: 0 })
        );
        assert_eq!(
            Action::parse("stem_fx_reset", Some(3), None, None),
            Some(Action::StemFxReset { deck: 2 })
        );
        assert!(Action::StemFilter { deck: 0, stem: 0 }.is_continuous());
        assert!(!Action::StemFxRoute { deck: 0, slot: 0, stem: 0 }.is_continuous());
    }

    #[test]
    fn parses_stem_actions() {
        assert_eq!(
            Action::parse("stem_gain", Some(2), Some(3), None),
            Some(Action::StemGain { deck: 1, stem: 2 })
        );
        assert_eq!(
            Action::parse("stem_mute_drums", Some(1), None, None),
            Some(Action::StemMute { deck: 0, stem: 1 })
        );
        assert_eq!(
            Action::parse("stem_solo", Some(1), Some(9), None),
            Some(Action::StemSolo { deck: 0, stem: 3 })
        );
        assert_eq!(Action::parse("acapella", Some(2), None, None), Some(Action::StemAcapella { deck: 1 }));
        assert_eq!(Action::parse("stem_mute_kazoo", Some(1), None, None), None);
        assert!(Action::StemGain { deck: 0, stem: 0 }.is_continuous());
        assert!(!Action::StemMute { deck: 0, stem: 0 }.is_continuous());
    }
}
