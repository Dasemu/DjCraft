//! The HID mapping file: which device it is for, which report fields are controls, and which
//! output report fields show application state. See `docs/HID.md` for the reference.

use crate::backend::{DeviceInfo, MAX_REPORT};
use crate::field::{Endian, Field};
use djcraft_midi::{Action, OutputState};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::Path;

/// Most inputs or outputs a mapping may declare (a sanity cap for hostile files).
pub const MAX_ENTRIES: usize = 4096;
/// Default minimum interval between two sends of the same output report, in milliseconds.
pub const DEFAULT_MIN_INTERVAL_MS: u32 = 10;

/// Which device a mapping is for. Every present criterion must match.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DeviceMatch {
    /// USB vendor id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vendor_id: Option<u16>,
    /// USB product id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub product_id: Option<u16>,
    /// HID usage page of the interface.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_page: Option<u16>,
    /// HID usage of the interface.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<u16>,
    /// USB interface number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interface: Option<i32>,
    /// Case-insensitive substring of the product string.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

impl DeviceMatch {
    /// A matcher that selects exactly this interface of a device (ids, usage and interface).
    pub fn for_device(d: &DeviceInfo) -> Self {
        Self {
            vendor_id: Some(d.vendor_id),
            product_id: Some(d.product_id),
            usage_page: (d.usage_page != 0).then_some(d.usage_page),
            usage: (d.usage_page != 0).then_some(d.usage),
            interface: (d.interface >= 0).then_some(d.interface),
            name: None,
        }
    }

    /// Whether any criterion is set (an empty matcher matches nothing, never everything).
    pub fn is_specified(&self) -> bool {
        self.vendor_id.is_some()
            || self.product_id.is_some()
            || self.usage_page.is_some()
            || self.usage.is_some()
            || self.interface.is_some()
            || self.name.as_deref().is_some_and(|n| !n.is_empty())
    }

    /// Whether `d` satisfies every criterion.
    pub fn matches(&self, d: &DeviceInfo) -> bool {
        self.is_specified()
            && self.vendor_id.is_none_or(|v| v == d.vendor_id)
            && self.product_id.is_none_or(|v| v == d.product_id)
            && self.usage_page.is_none_or(|v| v == d.usage_page)
            && self.usage.is_none_or(|v| v == d.usage)
            && self.interface.is_none_or(|v| v == d.interface)
            && self
                .name
                .as_deref()
                .filter(|n| !n.is_empty())
                .is_none_or(|n| d.product.to_lowercase().contains(&n.to_lowercase()))
    }
}

/// How an input field is interpreted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InputKind {
    /// A bit (or small field) that is non-zero while pressed.
    #[default]
    Button,
    /// A fader or knob: raw `min..max` becomes 0..1.
    Absolute,
    /// An endless encoder.
    Relative,
    /// A jog wheel: a position counter turned into a smoothed velocity.
    Jog,
}

/// How a relative encoder reports movement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Encoding {
    /// A free-running counter that wraps (8- or 16-bit, any width); the step is the
    /// wrap-aware difference between two reports.
    #[default]
    Counter,
    /// The field itself is a signed step (two's complement), non-zero only while moving.
    Delta,
}

/// One control: a report field bound to an action.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InputMap {
    /// Action name, as in MIDI mappings (see `docs/MIDI.md`).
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
    /// Interpretation.
    #[serde(default)]
    pub kind: InputKind,
    /// Report id; the field is read only from reports whose first byte equals it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report: Option<u8>,
    /// Byte offset in the report as received (byte 0 is the report id of a numbered report).
    pub byte: usize,
    /// Bit offset of a sub-byte field, 0 = least significant.
    #[serde(default)]
    pub bit: u8,
    /// Width in bits (default: 1 for buttons, 8 otherwise).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bits: Option<u8>,
    /// Sign-extend the field (absolute fields).
    #[serde(default)]
    pub signed: bool,
    /// Byte order of fields wider than 8 bits.
    #[serde(default)]
    pub endian: Endian,
    /// Buttons: pressed when the bit is 0. Absolute: flip the direction.
    #[serde(default)]
    pub invert: bool,
    /// Absolute: raw value that means 0.0 (default: lowest possible).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<i64>,
    /// Absolute: raw value that means 1.0 (default: highest possible).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<i64>,
    /// Absolute: fraction (0..1) of the range around the centre that reads as exactly 0.5.
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub dead_zone: f32,
    /// Relative: how the field encodes movement.
    #[serde(default)]
    pub encoding: Encoding,
    /// Jog: counter steps per full turn (default 360, i.e. one step per degree).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ticks_per_rev: Option<u32>,
    /// Relative and jog: sensitivity multiplier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sensitivity: Option<f32>,
    /// Only active while shift is held (`true`) or not held (`false`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shift: Option<bool>,
}

fn is_zero_f32(v: &f32) -> bool {
    *v == 0.0
}

impl InputMap {
    /// A button on one bit.
    pub fn button(action: &str, deck: Option<usize>, report: Option<u8>, byte: usize, bit: u8) -> Self {
        Self {
            action: action.into(),
            deck,
            index: None,
            value: None,
            kind: InputKind::Button,
            report,
            byte,
            bit,
            bits: None,
            signed: false,
            endian: Endian::Little,
            invert: false,
            min: None,
            max: None,
            dead_zone: 0.0,
            encoding: Encoding::Counter,
            ticks_per_rev: None,
            sensitivity: None,
            shift: None,
        }
    }

    /// The parsed action (`Action::None` for an unknown name).
    pub fn parsed(&self) -> Action {
        Action::parse(&self.action, self.deck, self.index, self.value).unwrap_or(Action::None)
    }

    /// Width in bits after applying the per-kind default.
    pub fn width(&self) -> u8 {
        self.bits.unwrap_or(if self.kind == InputKind::Button { 1 } else { 8 })
    }

    /// The report field this input reads.
    pub fn field(&self) -> Field {
        let signed = self.signed
            || (matches!(self.kind, InputKind::Relative | InputKind::Jog)
                && self.encoding == Encoding::Delta);
        Field {
            report: self.report,
            byte: self.byte,
            bit: self.bit,
            bits: self.width(),
            signed,
            endian: self.endian,
        }
    }

    /// Raw range `(min, max)` of an absolute input, defaults applied.
    pub fn range(&self) -> (i64, i64) {
        let f = self.field();
        let (lo, hi) = if f.signed {
            (-(1i64 << (f.bits - 1)), (1i64 << (f.bits - 1)) - 1)
        } else {
            (0, f.mask() as i64)
        };
        (self.min.unwrap_or(lo), self.max.unwrap_or(hi))
    }

    fn validate(&self) -> Result<(), String> {
        if Action::parse(&self.action, self.deck, self.index, self.value).is_none() {
            return Err(format!("unknown action '{}'", self.action));
        }
        self.field().validate()?;
        if self.kind == InputKind::Absolute {
            let (lo, hi) = self.range();
            if lo == hi {
                return Err("min and max are equal".into());
            }
            if !(0.0..=1.0).contains(&self.dead_zone) {
                return Err("dead_zone must be between 0 and 1".into());
            }
        }
        if matches!(self.kind, InputKind::Relative | InputKind::Jog) && self.width() < 2 {
            return Err("relative and jog fields need at least 2 bits".into());
        }
        if self.ticks_per_rev == Some(0) {
            return Err("ticks_per_rev must be positive".into());
        }
        if self.sensitivity.is_some_and(|v| !v.is_finite()) {
            return Err("sensitivity must be a finite number".into());
        }
        Ok(())
    }
}

/// Binds an application state to a field of an output report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OutMap {
    /// Mirrored state (the names MIDI feedback uses: `playing`, `cue`, `vu`, ...).
    pub state: OutputState,
    /// Deck (1-based; defaults to 1 for deck states).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deck: Option<usize>,
    /// Index (hot cue, FX slot, sampler pad; 1-based).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<usize>,
    /// Output report id (0 = unnumbered).
    #[serde(default)]
    pub report: u8,
    /// Byte offset in the report buffer (byte 0 is the id of a numbered report).
    pub byte: usize,
    /// Bit offset of a sub-byte field.
    #[serde(default)]
    pub bit: u8,
    /// Width in bits (default 1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bits: Option<u8>,
    /// Byte order of fields wider than 8 bits.
    #[serde(default)]
    pub endian: Endian,
    /// Raw value when the state is true (default: all ones).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<u32>,
    /// Raw value when the state is false (default 0).
    #[serde(default)]
    pub off: u32,
    /// `vu` states: raw value at silence (default `off`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<u32>,
    /// `vu` states: raw value at full scale (default all ones).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<u32>,
}

impl OutMap {
    /// A one-bit on/off output.
    pub fn bit(
        state: OutputState,
        deck: Option<usize>,
        index: Option<usize>,
        report: u8,
        byte: usize,
        bit: u8,
    ) -> Self {
        Self {
            state,
            deck,
            index,
            report,
            byte,
            bit,
            bits: None,
            endian: Endian::Little,
            on: None,
            off: 0,
            min: None,
            max: None,
        }
    }

    /// The field written.
    pub fn field(&self) -> Field {
        Field {
            report: None,
            byte: self.byte,
            bit: self.bit,
            bits: self.bits.unwrap_or(1),
            signed: false,
            endian: self.endian,
        }
    }

    /// Raw value for "on".
    pub fn on_value(&self) -> u32 {
        self.on.unwrap_or(self.field().mask() as u32)
    }

    /// Raw value for "off" or silence.
    pub fn off_value(&self) -> u32 {
        if self.state.is_level() {
            self.min.unwrap_or(self.off)
        } else {
            self.off
        }
    }

    /// Raw value at full scale of a level state.
    pub fn full_value(&self) -> u32 {
        self.max.unwrap_or(self.field().mask() as u32)
    }

    fn validate(&self) -> Result<(), String> {
        self.field().validate()?;
        if usize::from(self.report) > 255 {
            return Err("report id out of range".into());
        }
        Ok(())
    }
}

/// Declares an output report's shape.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OutReportSpec {
    /// Report id (0 = unnumbered).
    pub id: u8,
    /// Total length in bytes as written (including the id byte of a numbered report). Default:
    /// just long enough for the bound fields.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length: Option<usize>,
    /// Bytes the report starts with (constant parts the mapping does not bind), padded with zeros.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub initial: Vec<u8>,
    /// Minimum milliseconds between two sends (default 10).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_interval_ms: Option<u32>,
}

/// A raw report sent when connecting (`[[init]]`) or on shutdown (`[[shutdown]]`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RawReport {
    /// Report id (0 = unnumbered).
    #[serde(default)]
    pub report: u8,
    /// Bytes exactly as sent: for a numbered report the first byte is the id.
    pub data: Vec<u8>,
}

/// A complete HID controller mapping.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct HidMapping {
    /// Display name.
    pub name: String,
    /// Which device it is for.
    #[serde(default)]
    pub device: DeviceMatch,
    /// Controls.
    #[serde(default, rename = "input", skip_serializing_if = "Vec::is_empty")]
    pub inputs: Vec<InputMap>,
    /// Feedback fields.
    #[serde(default, rename = "output", skip_serializing_if = "Vec::is_empty")]
    pub outputs: Vec<OutMap>,
    /// Shape of the output reports the feedback fields live in.
    #[serde(default, rename = "output_report", skip_serializing_if = "Vec::is_empty")]
    pub output_reports: Vec<OutReportSpec>,
    /// Raw reports sent after connecting.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub init: Vec<RawReport>,
    /// Raw reports sent on disconnect/exit, after every bound output was switched off.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shutdown: Vec<RawReport>,
}

impl HidMapping {
    /// Parse and validate TOML text.
    pub fn from_toml(text: &str) -> Result<HidMapping, String> {
        let table: toml::Table = toml::from_str(text).map_err(|e| e.to_string())?;
        reject_feature_reports(&table)?;
        let m: HidMapping = toml::from_str(text).map_err(|e| e.to_string())?;
        m.validate()?;
        Ok(m)
    }

    /// Serialise to TOML.
    pub fn to_toml(&self) -> String {
        toml::to_string_pretty(self).unwrap_or_default()
    }

    /// Load and validate a file.
    pub fn load(path: &Path) -> anyhow::Result<HidMapping> {
        let text = std::fs::read_to_string(path)?;
        Self::from_toml(&text).map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))
    }

    /// Save to a file.
    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        std::fs::write(path, self.to_toml())?;
        Ok(())
    }

    /// Check everything a decoder or assembler relies on. The first problem is reported with the
    /// entry it concerns.
    pub fn validate(&self) -> Result<(), String> {
        if self.inputs.len() > MAX_ENTRIES || self.outputs.len() > MAX_ENTRIES {
            return Err(format!("more than {MAX_ENTRIES} inputs or outputs"));
        }
        if !self.device.is_specified() {
            return Err("[device] needs at least a vendor_id or a name".into());
        }
        for (i, m) in self.inputs.iter().enumerate() {
            m.validate().map_err(|e| format!("input #{}: {e}", i + 1))?;
        }
        for (i, o) in self.outputs.iter().enumerate() {
            o.validate().map_err(|e| format!("output #{}: {e}", i + 1))?;
        }
        let mut ids = HashSet::new();
        for s in &self.output_reports {
            if !ids.insert(s.id) {
                return Err(format!("output_report id {} is declared twice", s.id));
            }
            if s.length.is_some_and(|l| l == 0 || l > MAX_REPORT) || s.initial.len() > MAX_REPORT {
                return Err(format!("output_report {}: length must be 1..={MAX_REPORT}", s.id));
            }
        }
        for r in self.init.iter().chain(&self.shutdown) {
            if r.data.is_empty() || r.data.len() > MAX_REPORT {
                return Err(format!("raw report {}: data must be 1..={MAX_REPORT} bytes", r.report));
            }
        }
        Ok(())
    }

    /// Replace or add an input (same field and shift layer replaces).
    pub fn bind_input(&mut self, input: InputMap) {
        self.inputs.retain(|i| {
            !(i.report == input.report
                && i.byte == input.byte
                && i.bit == input.bit
                && i.width() == input.width()
                && i.shift == input.shift)
        });
        self.inputs.push(input);
    }

    /// Replace or add an output (same state, deck and index replaces).
    pub fn bind_output(&mut self, out: OutMap) {
        self.outputs.retain(|o| !(o.state == out.state && o.deck == out.deck && o.index == out.index));
        self.outputs.push(out);
    }
}

/// Feature reports need ioctls, which this build does not use. A mapping that asks for one is
/// refused with the entry, instead of silently sending an output report the device would ignore.
fn reject_feature_reports(table: &toml::Table) -> Result<(), String> {
    for section in ["output_report", "init", "shutdown"] {
        let Some(toml::Value::Array(entries)) = table.get(section) else { continue };
        for (i, e) in entries.iter().enumerate() {
            if e.get("feature").is_some_and(|f| f.as_bool() != Some(false)) {
                return Err(format!(
                    "{section} #{}: feature reports are not supported (remove `feature`; only output reports are sent)",
                    i + 1
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matcher_requires_every_criterion_and_never_matches_everything() {
        let d = DeviceInfo {
            vendor_id: 0x1234,
            product_id: 0x5678,
            product: "Fictional Deck".into(),
            usage_page: 0xFF00,
            usage: 1,
            interface: 2,
            ..Default::default()
        };
        assert!(!DeviceMatch::default().matches(&d));
        let m = DeviceMatch { vendor_id: Some(0x1234), ..Default::default() };
        assert!(m.matches(&d));
        assert!(!DeviceMatch { product_id: Some(1), ..m.clone() }.matches(&d));
        assert!(DeviceMatch { name: Some("fictional".into()), ..m.clone() }.matches(&d));
        assert!(!DeviceMatch { name: Some("other".into()), ..m.clone() }.matches(&d));
        assert!(!DeviceMatch { interface: Some(0), ..m.clone() }.matches(&d));
        assert!(DeviceMatch::for_device(&d).matches(&d));
        assert!(!DeviceMatch::for_device(&d).matches(&DeviceInfo { interface: 3, ..d.clone() }));
    }

    #[test]
    fn toml_round_trips_and_accepts_hex_ids() {
        let text = r#"
name = "t"
[device]
vendor_id = 0xF00D
product_id = 0x0001
[[input]]
action = "play"
deck = 1
byte = 1
bit = 0
[[output]]
state = "playing"
deck = 1
report = 2
byte = 1
bit = 3
"#;
        let m = HidMapping::from_toml(text).unwrap();
        assert_eq!(m.device.vendor_id, Some(0xF00D));
        assert_eq!(m.inputs[0].kind, InputKind::Button);
        assert_eq!(HidMapping::from_toml(&m.to_toml()).unwrap(), m);
    }

    #[test]
    fn validation_reports_the_offending_entry() {
        let base = |extra: &str| {
            format!("name='t'\n[device]\nvendor_id=1\n[[input]]\naction='play'\nbyte=1\n{extra}\n")
        };
        assert!(HidMapping::from_toml(&base("")).is_ok());
        let e = HidMapping::from_toml(&base("bit = 9")).unwrap_err();
        assert!(e.contains("input #1"), "{e}");
        assert!(HidMapping::from_toml(&base("kind='absolute'\nbits=8\nmin=5\nmax=5")).is_err());
        assert!(HidMapping::from_toml(&base("kind='jog'\nbits=1")).is_err());
        assert!(HidMapping::from_toml("name='t'\n[[input]]\naction='play'\nbyte=1\n").is_err());
        let bad_action = "name='t'\n[device]\nvendor_id=1\n[[input]]\naction='nonsense'\nbyte=1\n";
        assert!(HidMapping::from_toml(bad_action).unwrap_err().contains("nonsense"));
        let dup = "name='t'\n[device]\nvendor_id=1\n[[output_report]]\nid=1\n[[output_report]]\nid=1\n";
        assert!(HidMapping::from_toml(dup).is_err());
    }

    #[test]
    fn binding_replaces_the_same_field_and_layer_only() {
        let mut m = HidMapping::default();
        m.bind_input(InputMap::button("play", Some(1), None, 1, 0));
        m.bind_input(InputMap::button("cue", Some(1), None, 1, 0));
        assert_eq!(m.inputs.len(), 1);
        assert_eq!(m.inputs[0].action, "cue");
        let mut shifted = InputMap::button("sync", Some(1), None, 1, 0);
        shifted.shift = Some(true);
        m.bind_input(shifted);
        assert_eq!(m.inputs.len(), 2);
    }

    #[test]
    fn a_mapping_asking_for_feature_reports_is_refused_with_the_entry() {
        let base = "name = \"x\"\n[device]\nvendor_id = 1\n";
        let err =
            HidMapping::from_toml(&format!("{base}[[init]]\nreport = 9\nfeature = true\ndata = [9, 1]\n"))
                .unwrap_err();
        assert!(err.contains("init #1") && err.contains("feature"), "{err}");
        let err =
            HidMapping::from_toml(&format!("{base}[[output_report]]\nid = 1\nfeature = true\n")).unwrap_err();
        assert!(err.contains("output_report #1"), "{err}");
        // `feature = false` says nothing the format does not already say.
        assert!(HidMapping::from_toml(&format!("{base}[[output_report]]\nid = 1\nfeature = false\n")).is_ok());
    }
}
