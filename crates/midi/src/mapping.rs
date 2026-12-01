//! Mapping files and the dispatcher that applies them.

use crate::action::{Action, ControlEvent};
use crate::input::RawMidi;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Kind of MIDI message a control listens to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ControlKind {
    /// Note on/off.
    Note,
    /// Control change.
    Cc,
    /// Pitch bend (14-bit, `number` ignored).
    PitchBend,
}

/// How a control's value is interpreted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// Button: fire on press (value > 0) and release.
    #[default]
    Button,
    /// Knob/fader: absolute 0..127 → 0..1.
    Absolute,
    /// Relative encoder, two's complement (1..63 = +, 65..127 = −).
    Relative,
    /// Relative encoder, sign-bit (0x01 = +1, 0x41 = −1) style.
    RelativeSigned,
    /// Jog wheel: like `Relative` but scaled for scratching.
    Jog,
}

/// One control mapping (as written in TOML).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ControlMap {
    /// Message type.
    #[serde(rename = "type")]
    pub kind: ControlKind,
    /// MIDI channel 0–15.
    pub channel: u8,
    /// Note or CC number.
    #[serde(default)]
    pub number: u8,
    /// Action name (see [`Action::parse`]).
    pub action: String,
    /// Deck (1-based).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deck: Option<usize>,
    /// Index (hot cue, pad, slot; 1-based).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<usize>,
    /// Extra value (loop beats, beat jump size, fx param index).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<f64>,
    /// Interpretation mode.
    #[serde(default)]
    pub mode: Mode,
    /// Only active while shift is held (`true`) or not held (`false`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shift: Option<bool>,
    /// Sensitivity multiplier for relative/jog controls.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sensitivity: Option<f32>,
}

impl ControlMap {
    /// Parsed action.
    pub fn parsed(&self) -> Action {
        Action::parse(&self.action, self.deck, self.index, self.value).unwrap_or(Action::None)
    }
}

/// A complete controller mapping.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Mapping {
    /// Display name.
    pub name: String,
    /// Substring matched against the MIDI port name for auto-selection.
    #[serde(default)]
    pub device: String,
    /// Controls.
    #[serde(default)]
    pub controls: Vec<ControlMap>,
    /// Controller feedback (LEDs, meters). Empty for input-only mappings.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outputs: Vec<OutputMap>,
    /// Raw messages sent when the output connects (e.g. to enter a controller mode).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub init: Vec<RawOut>,
    /// Raw messages sent on disconnect/exit, after every mapped output was switched off.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shutdown: Vec<RawOut>,
}

/// Application state an output can mirror.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputState {
    /// Deck is playing.
    Playing,
    /// Lit when parked at the cue point, blinking while previewing.
    Cue,
    /// Deck is synced.
    Sync,
    /// Deck is the sync master.
    Master,
    /// Key lock enabled.
    Keylock,
    /// Slip enabled.
    Slip,
    /// Quantise enabled.
    Quantize,
    /// Headphone cue enabled.
    Pfl,
    /// A loop is active.
    LoopActive,
    /// Hot cue `index` is set.
    HotCue,
    /// FX slot `index` is enabled.
    FxEnabled,
    /// A track is loaded.
    Loaded,
    /// Blinks during the last 30 s of a playing track.
    EndWarning,
    /// Flashes on every beat.
    Beat,
    /// Deck channel level.
    Vu,
    /// Master level.
    VuMaster,
    /// Recording.
    Recording,
    /// Sampler pad `index` is playing.
    SamplerPad,
    /// Shift is held.
    Shift,
}

impl OutputState {
    /// All states, in documentation order.
    pub const ALL: [OutputState; 19] = [
        OutputState::Playing,
        OutputState::Cue,
        OutputState::Sync,
        OutputState::Master,
        OutputState::Keylock,
        OutputState::Slip,
        OutputState::Quantize,
        OutputState::Pfl,
        OutputState::LoopActive,
        OutputState::HotCue,
        OutputState::FxEnabled,
        OutputState::Loaded,
        OutputState::EndWarning,
        OutputState::Beat,
        OutputState::Vu,
        OutputState::VuMaster,
        OutputState::Recording,
        OutputState::SamplerPad,
        OutputState::Shift,
    ];

    /// Human-readable label.
    pub fn label(self) -> &'static str {
        match self {
            OutputState::Playing => "Playing",
            OutputState::Cue => "Cue",
            OutputState::Sync => "Sync",
            OutputState::Master => "Master",
            OutputState::Keylock => "Key lock",
            OutputState::Slip => "Slip",
            OutputState::Quantize => "Quantize",
            OutputState::Pfl => "Headphone cue",
            OutputState::LoopActive => "Loop active",
            OutputState::HotCue => "Hot cue (index)",
            OutputState::FxEnabled => "FX enabled (slot)",
            OutputState::Loaded => "Track loaded",
            OutputState::EndWarning => "End warning",
            OutputState::Beat => "Beat",
            OutputState::Vu => "Channel VU",
            OutputState::VuMaster => "Master VU",
            OutputState::Recording => "Recording",
            OutputState::SamplerPad => "Sampler pad (index)",
            OutputState::Shift => "Shift",
        }
    }

    /// Whether the state belongs to a deck.
    pub fn needs_deck(self) -> bool {
        !matches!(
            self,
            OutputState::VuMaster | OutputState::Recording | OutputState::SamplerPad | OutputState::Shift
        )
    }

    /// Whether the state needs an `index` (1-based).
    pub fn needs_index(self) -> bool {
        matches!(self, OutputState::HotCue | OutputState::FxEnabled | OutputState::SamplerPad)
    }

    /// Whether the state is a continuous level (uses `min`/`max`).
    pub fn is_level(self) -> bool {
        matches!(self, OutputState::Vu | OutputState::VuMaster)
    }
}

fn default_on() -> u8 {
    127
}

/// Binds an application state to a MIDI message sent to the controller.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OutputMap {
    /// Mirrored state.
    pub state: OutputState,
    /// Message type (`note` or `cc`).
    #[serde(rename = "type")]
    pub kind: ControlKind,
    /// MIDI channel 0–15.
    pub channel: u8,
    /// Note or CC number.
    pub number: u8,
    /// Value (velocity) when the state is true.
    #[serde(default = "default_on")]
    pub on: u8,
    /// Value when the state is false.
    #[serde(default)]
    pub off: u8,
    /// Deck (1-based; defaults to 1 for deck states).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deck: Option<usize>,
    /// Index (hot cue, FX slot, sampler pad; 1-based).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<usize>,
    /// For `vu`/`vu_master`: output value at silence (default 0).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<u8>,
    /// For `vu`/`vu_master`: output value at full scale (default 127).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<u8>,
}

impl OutputMap {
    /// A simple on/off output with default values.
    pub fn new(
        state: OutputState,
        kind: ControlKind,
        channel: u8,
        number: u8,
        deck: Option<usize>,
        index: Option<usize>,
    ) -> Self {
        Self { state, kind, channel, number, on: 127, off: 0, deck, index, min: None, max: None }
    }

    /// Status byte for this output (`None` for unsupported kinds).
    pub fn status(&self) -> Option<u8> {
        match self.kind {
            ControlKind::Note => Some(0x90 | (self.channel & 0x0F)),
            ControlKind::Cc => Some(0xB0 | (self.channel & 0x0F)),
            ControlKind::PitchBend => None,
        }
    }
}

/// A raw message in `[[init]]` / `[[shutdown]]`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RawOut {
    /// Message type (`note` or `cc`).
    #[serde(rename = "type")]
    pub kind: ControlKind,
    /// MIDI channel 0–15.
    pub channel: u8,
    /// Note or CC number.
    pub number: u8,
    /// Value.
    pub value: u8,
}

impl RawOut {
    /// Encode as a 3-byte message (`None` for unsupported kinds).
    pub fn bytes(&self) -> Option<[u8; 3]> {
        let status = match self.kind {
            ControlKind::Note => 0x90,
            ControlKind::Cc => 0xB0,
            ControlKind::PitchBend => return None,
        };
        Some([status | (self.channel & 0x0F), self.number & 0x7F, self.value & 0x7F])
    }
}

impl Mapping {
    /// Parse from TOML text.
    pub fn from_toml(text: &str) -> Result<Mapping, toml::de::Error> {
        toml::from_str(text)
    }

    /// Serialise to TOML.
    pub fn to_toml(&self) -> String {
        toml::to_string_pretty(self).unwrap_or_default()
    }

    /// Load from a file.
    pub fn load(path: &std::path::Path) -> anyhow::Result<Mapping> {
        Ok(Self::from_toml(&std::fs::read_to_string(path)?)?)
    }

    /// Save to a file.
    pub fn save(&self, path: &std::path::Path) -> anyhow::Result<()> {
        std::fs::write(path, self.to_toml())?;
        Ok(())
    }

    /// Replace or add an output (same state, deck and index replaces).
    pub fn bind_output(&mut self, out: OutputMap) {
        self.outputs.retain(|o| !(o.state == out.state && o.deck == out.deck && o.index == out.index));
        self.outputs.push(out);
    }

    /// Replace or add the mapping for a physical control.
    pub fn bind(
        &mut self,
        kind: ControlKind,
        channel: u8,
        number: u8,
        shift: Option<bool>,
        control: ControlMap,
    ) {
        self.controls
            .retain(|c| !(c.kind == kind && c.channel == channel && c.number == number && c.shift == shift));
        self.controls.push(control);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct ControlKey {
    kind: ControlKind,
    channel: u8,
    number: u8,
}

/// Translates raw MIDI into [`ControlEvent`]s according to a [`Mapping`].
#[derive(Debug, Default)]
pub struct Dispatcher {
    table: HashMap<ControlKey, Vec<ControlMap>>,
    shift: bool,
    /// Last absolute value per control (for soft takeover / display).
    last_values: HashMap<ControlKey, u8>,
}

impl Dispatcher {
    /// Build from a mapping.
    pub fn new(mapping: &Mapping) -> Self {
        let mut table: HashMap<ControlKey, Vec<ControlMap>> = HashMap::new();
        for c in &mapping.controls {
            table
                .entry(ControlKey {
                    kind: c.kind,
                    channel: c.channel & 0x0F,
                    number: if c.kind == ControlKind::PitchBend { 0 } else { c.number },
                })
                .or_default()
                .push(c.clone());
        }
        Self { table, shift: false, last_values: HashMap::new() }
    }

    /// Whether shift is currently held.
    pub fn shift(&self) -> bool {
        self.shift
    }

    /// Decode a raw message into (kind, channel, number, value, pressed).
    pub fn decode(msg: &RawMidi) -> Option<(ControlKind, u8, u8, u16, bool)> {
        let status = msg.status & 0xF0;
        let channel = msg.status & 0x0F;
        match status {
            0x90 => Some((ControlKind::Note, channel, msg.data1, msg.data2 as u16, msg.data2 > 0)),
            0x80 => Some((ControlKind::Note, channel, msg.data1, 0, false)),
            0xB0 => Some((ControlKind::Cc, channel, msg.data1, msg.data2 as u16, msg.data2 > 0)),
            0xE0 => {
                let v = ((msg.data2 as u16) << 7) | msg.data1 as u16;
                Some((ControlKind::PitchBend, channel, 0, v, true))
            }
            _ => None,
        }
    }

    /// Translate one raw message into zero or more control events.
    pub fn dispatch(&mut self, msg: &RawMidi) -> Vec<ControlEvent> {
        let Some((kind, channel, number, value, pressed)) = Self::decode(msg) else {
            return Vec::new();
        };
        let key = ControlKey { kind, channel, number };
        let Some(maps) = self.table.get(&key) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        let shift_now = self.shift;
        let mut new_shift = None;
        for m in maps {
            if let Some(want) = m.shift {
                if want != shift_now {
                    continue;
                }
            }
            let action = m.parsed();
            if action == Action::Shift {
                new_shift = Some(pressed);
                continue;
            }
            let sens = m.sensitivity.unwrap_or(1.0);
            let ev = match (m.mode, kind) {
                (_, ControlKind::PitchBend) => ControlEvent {
                    action,
                    value: value as f32 / 16383.0,
                    relative: false,
                    pressed: true,
                    shift: shift_now,
                },
                (Mode::Absolute, _) => ControlEvent {
                    action,
                    value: (value as f32 / 127.0).clamp(0.0, 1.0),
                    relative: false,
                    pressed: true,
                    shift: shift_now,
                },
                (Mode::Relative, _) | (Mode::Jog, _) => {
                    let v = value as u8;
                    let delta = if v < 64 { v as f32 } else { v as f32 - 128.0 };
                    let scale = if m.mode == Mode::Jog { 1.0 } else { 1.0 / 16.0 };
                    ControlEvent {
                        action,
                        value: delta * scale * sens,
                        relative: true,
                        pressed: true,
                        shift: shift_now,
                    }
                }
                (Mode::RelativeSigned, _) => {
                    let v = value as u8;
                    let delta = if v & 0x40 != 0 { -((v & 0x3F) as f32) } else { (v & 0x3F) as f32 };
                    ControlEvent {
                        action,
                        value: delta / 16.0 * sens,
                        relative: true,
                        pressed: true,
                        shift: shift_now,
                    }
                }
                (Mode::Button, _) => {
                    if action.is_continuous() {
                        // A button mapped to a continuous action: treat as absolute.
                        ControlEvent {
                            action,
                            value: (value as f32 / 127.0).clamp(0.0, 1.0),
                            relative: false,
                            pressed: true,
                            shift: shift_now,
                        }
                    } else {
                        ControlEvent {
                            action,
                            value: if pressed { 1.0 } else { 0.0 },
                            relative: false,
                            pressed,
                            shift: shift_now,
                        }
                    }
                }
            };
            out.push(ev);
        }
        if let Some(s) = new_shift {
            self.shift = s;
        }
        if kind != ControlKind::PitchBend {
            self.last_values.insert(key, value as u8);
        }
        out
    }
}

/// A sensible default mapping for generic 2-deck controllers (notes on channel 1
/// for deck 1 and channel 2 for deck 2; CCs for mixer). Users can MIDI-learn over it.
pub fn default_mapping() -> Mapping {
    let mut controls = Vec::new();
    for deck in 1..=2usize {
        let ch = (deck - 1) as u8;
        let mut note =
            |number: u8, action: &str, index: Option<usize>, value: Option<f64>, shift: Option<bool>| {
                controls.push(ControlMap {
                    kind: ControlKind::Note,
                    channel: ch,
                    number,
                    action: action.into(),
                    deck: Some(deck),
                    index,
                    value,
                    mode: Mode::Button,
                    shift,
                    sensitivity: None,
                });
            };
        note(0x0B, "play", None, None, None);
        note(0x0C, "cue", None, None, None);
        note(0x58, "sync", None, None, None);
        note(0x1A, "keylock", None, None, None);
        note(0x40, "slip", None, None, None);
        note(0x36, "jog_touch", None, None, None);
        note(0x14, "loop_in", None, None, None);
        note(0x15, "loop_out", None, None, None);
        note(0x4D, "reloop", None, None, None);
        note(0x34, "loop_halve", None, None, None);
        note(0x35, "loop_double", None, None, None);
        note(0x54, "pfl", None, None, None);
        note(0x3F, "shift", None, None, None);
        for i in 1..=8usize {
            note(0x60 + (i as u8 - 1), "hot_cue", Some(i), None, Some(false));
            note(0x60 + (i as u8 - 1), "delete_hot_cue", Some(i), None, Some(true));
        }
        for (i, beats) in [1.0, 2.0, 4.0, 8.0].iter().enumerate() {
            note(0x70 + i as u8, "auto_loop", None, Some(*beats), None);
        }
        let mut cc = |number: u8, action: &str, mode: Mode, index: Option<usize>, value: Option<f64>| {
            controls.push(ControlMap {
                kind: ControlKind::Cc,
                channel: ch,
                number,
                action: action.into(),
                deck: Some(deck),
                index,
                value,
                mode,
                shift: None,
                sensitivity: None,
            });
        };
        cc(0x00, "tempo", Mode::Absolute, None, None);
        cc(0x13, "volume", Mode::Absolute, None, None);
        cc(0x16, "gain", Mode::Absolute, None, None);
        cc(0x07, "eq_high", Mode::Absolute, None, None);
        cc(0x0B, "eq_mid", Mode::Absolute, None, None);
        cc(0x0F, "eq_low", Mode::Absolute, None, None);
        cc(0x1A, "filter", Mode::Absolute, None, None);
        cc(0x22, "jog", Mode::Jog, None, None);
        for slot in 1..=3usize {
            cc(0x30 + slot as u8, "fx_param", Mode::Absolute, Some(slot), Some(1.0));
            cc(0x34 + slot as u8, "fx_mix", Mode::Absolute, Some(slot), None);
        }
    }
    // Global controls on channel 7.
    for (number, action) in
        [(0x1F, "crossfader"), (0x17, "master_volume"), (0x0D, "headphone_volume"), (0x0C, "headphone_mix")]
    {
        controls.push(ControlMap {
            kind: ControlKind::Cc,
            channel: 6,
            number,
            action: action.into(),
            deck: None,
            index: None,
            value: None,
            mode: Mode::Absolute,
            shift: None,
            sensitivity: None,
        });
    }
    controls.push(ControlMap {
        kind: ControlKind::Cc,
        channel: 6,
        number: 0x00,
        action: "browse".into(),
        deck: None,
        index: None,
        value: None,
        mode: Mode::Relative,
        shift: None,
        sensitivity: None,
    });
    for deck in 1..=2usize {
        controls.push(ControlMap {
            kind: ControlKind::Note,
            channel: 6,
            number: 0x46 + deck as u8 - 1,
            action: "load".into(),
            deck: Some(deck),
            index: None,
            value: None,
            mode: Mode::Button,
            shift: None,
            sensitivity: None,
        });
    }
    for i in 1..=8usize {
        controls.push(ControlMap {
            kind: ControlKind::Note,
            channel: 7,
            number: 0x30 + i as u8 - 1,
            action: "sampler_pad".into(),
            deck: None,
            index: Some(i),
            value: None,
            mode: Mode::Button,
            shift: None,
            sensitivity: None,
        });
    }
    let mut outputs = Vec::new();
    for deck in 1..=2usize {
        let ch = (deck - 1) as u8;
        let mut note = |state: OutputState, number: u8, index: Option<usize>| {
            outputs.push(OutputMap::new(state, ControlKind::Note, ch, number, Some(deck), index));
        };
        note(OutputState::Playing, 0x0B, None);
        note(OutputState::Cue, 0x0C, None);
        note(OutputState::Sync, 0x58, None);
        note(OutputState::Keylock, 0x1A, None);
        note(OutputState::Slip, 0x40, None);
        note(OutputState::Pfl, 0x54, None);
        note(OutputState::LoopActive, 0x4D, None);
        for i in 1..=8usize {
            note(OutputState::HotCue, 0x60 + (i as u8 - 1), Some(i));
        }
    }
    Mapping {
        name: "Generic 2-deck controller".into(),
        device: String::new(),
        controls,
        outputs,
        init: Vec::new(),
        shutdown: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toml_roundtrip_and_dispatch() {
        let m = default_mapping();
        let text = m.to_toml();
        let back = Mapping::from_toml(&text).unwrap();
        assert_eq!(m, back);

        let mut d = Dispatcher::new(&m);
        // Deck 1 play press.
        let ev = d.dispatch(&RawMidi::new(0x90, 0x0B, 127));
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0].action, Action::Play { deck: 0 });
        assert!(ev[0].pressed);
        // Deck 2 volume CC.
        let ev = d.dispatch(&RawMidi::new(0xB1, 0x13, 64));
        assert_eq!(ev[0].action, Action::Volume { deck: 1 });
        assert!((ev[0].value - 64.0 / 127.0).abs() < 1e-6);
        // Shift + hot cue 3 on deck 1 = delete.
        d.dispatch(&RawMidi::new(0x90, 0x3F, 127));
        assert!(d.shift());
        let ev = d.dispatch(&RawMidi::new(0x90, 0x62, 127));
        assert_eq!(ev[0].action, Action::DeleteHotCue { deck: 0, index: 2 });
        d.dispatch(&RawMidi::new(0x80, 0x3F, 0));
        let ev = d.dispatch(&RawMidi::new(0x90, 0x62, 127));
        assert_eq!(ev[0].action, Action::HotCue { deck: 0, index: 2 });
        // Jog relative negative.
        let ev = d.dispatch(&RawMidi::new(0xB0, 0x22, 126));
        assert!(ev[0].relative);
        assert!((ev[0].value + 2.0).abs() < 1e-6);
        // Browse encoder.
        let ev = d.dispatch(&RawMidi::new(0xB6, 0x00, 1));
        assert_eq!(ev[0].action, Action::BrowseScroll);
        assert!(ev[0].value > 0.0);
    }

    #[test]
    fn outputs_roundtrip_and_old_files_parse() {
        let m = default_mapping();
        assert!(!m.outputs.is_empty());
        let mut m2 = m.clone();
        m2.init.push(RawOut { kind: ControlKind::Cc, channel: 0, number: 1, value: 2 });
        m2.shutdown.push(RawOut { kind: ControlKind::Note, channel: 1, number: 3, value: 4 });
        let mut vu = OutputMap::new(OutputState::Vu, ControlKind::Cc, 0, 0x40, Some(2), None);
        vu.max = Some(8);
        m2.bind_output(vu);
        assert_eq!(Mapping::from_toml(&m2.to_toml()).unwrap(), m2);
        // Files written before outputs existed still load.
        let old =
            Mapping::from_toml("name = \"x\"\n[[controls]]\ntype=\"note\"\nchannel=0\naction=\"play\"\n")
                .unwrap();
        assert!(old.outputs.is_empty() && old.init.is_empty());
        // Defaults for on/off.
        let o = Mapping::from_toml(
            "name=\"x\"\n[[outputs]]\nstate=\"loop_active\"\ntype=\"note\"\nchannel=2\nnumber=5\ndeck=1\n",
        )
        .unwrap();
        assert_eq!((o.outputs[0].on, o.outputs[0].off), (127, 0));
        assert_eq!(o.outputs[0].state, OutputState::LoopActive);
    }

    #[test]
    fn bind_output_replaces_same_state() {
        let mut m = default_mapping();
        let n = m.outputs.len();
        m.bind_output(OutputMap::new(OutputState::Playing, ControlKind::Note, 5, 9, Some(1), None));
        assert_eq!(m.outputs.len(), n);
        assert!(m.outputs.iter().any(|o| o.channel == 5 && o.number == 9));
    }

    #[test]
    fn parse_custom_file() {
        let text = r#"
name = "My controller"
device = "DDJ"

[[controls]]
type = "note"
channel = 0
number = 20
action = "auto_loop"
deck = 2
value = 8

[[controls]]
type = "cc"
channel = 3
number = 9
action = "fx_param"
deck = 1
index = 2
value = 2
mode = "absolute"
"#;
        let m = Mapping::from_toml(text).unwrap();
        assert_eq!(m.controls[0].parsed(), Action::AutoLoop { deck: 1, beats: 8.0 });
        assert_eq!(m.controls[1].parsed(), Action::FxParam { deck: 0, slot: 1, index: 1 });
    }
}
