//! Output side: assembles full output reports from the bound fields and sends a report only
//! when its bytes changed (rate limited). The decision of what each state shows is shared with
//! MIDI feedback ([`djcraft_midi::feedback::state_value`]).

use crate::backend::{OutKind, OutReport, MAX_REPORT};
use crate::mapping::{HidMapping, OutMap, OutReportSpec, DEFAULT_MIN_INTERVAL_MS};
use djcraft_midi::feedback::{state_value, FeedbackSnapshot, StateValue, VU_INTERVAL};

#[derive(Debug)]
struct ReportBuf {
    id: u8,
    kind: OutKind,
    /// Constant parts and the id byte; bound fields are written on top of it.
    base: Vec<u8>,
    min_interval: f64,
    last_sent: Option<Vec<u8>>,
    last_time: f64,
    /// Indices into `HidFeedback::outputs`.
    bound: Vec<usize>,
}

/// Computes output reports and diffs them against what the device already shows.
#[derive(Debug, Default)]
pub struct HidFeedback {
    outputs: Vec<OutMap>,
    reports: Vec<ReportBuf>,
    /// Last raw value computed per output (level outputs keep theirs between VU ticks).
    current: Vec<u32>,
    last_vu: Option<f64>,
    test: bool,
}

/// Length and constant bytes of a report: the declared spec, or just enough for the fields.
fn layout(id: u8, spec: Option<&OutReportSpec>, outputs: &[&OutMap]) -> Vec<u8> {
    let needed = outputs.iter().map(|o| o.byte.saturating_add(o.field().byte_len())).max().unwrap_or(1);
    let len = spec
        .and_then(|s| s.length)
        .unwrap_or_else(|| needed.max(spec.map_or(0, |s| s.initial.len())).max(1))
        .clamp(1, MAX_REPORT);
    let mut base = vec![0u8; len];
    if let Some(s) = spec {
        for (d, b) in base.iter_mut().zip(&s.initial) {
            *d = *b;
        }
    }
    if id != 0 {
        if let Some(b) = base.first_mut() {
            *b = id;
        }
    }
    base
}

impl HidFeedback {
    /// Build for a mapping. The first [`update`](Self::update) sends every report.
    pub fn new(mapping: &HidMapping) -> Self {
        let mut f = Self::default();
        f.set_mapping(mapping);
        f
    }

    /// Currently configured outputs.
    pub fn outputs(&self) -> &[OutMap] {
        &self.outputs
    }

    /// Replace the outputs; the next update re-sends everything.
    pub fn set_mapping(&mut self, mapping: &HidMapping) {
        self.outputs = mapping.outputs.iter().filter(|o| o.field().validate().is_ok()).cloned().collect();
        let mut ids: Vec<u8> = Vec::new();
        for o in &self.outputs {
            if !ids.contains(&o.report) {
                ids.push(o.report);
            }
        }
        self.reports = ids
            .into_iter()
            .map(|id| {
                let spec = mapping.output_reports.iter().find(|s| s.id == id);
                let bound: Vec<usize> =
                    self.outputs.iter().enumerate().filter(|(_, o)| o.report == id).map(|(i, _)| i).collect();
                let refs: Vec<&OutMap> = bound.iter().filter_map(|i| self.outputs.get(*i)).collect();
                ReportBuf {
                    id,
                    kind: spec.map_or(OutKind::Output, OutReportSpec::kind),
                    base: layout(id, spec, &refs),
                    min_interval: f64::from(
                        spec.and_then(|s| s.min_interval_ms).unwrap_or(DEFAULT_MIN_INTERVAL_MS),
                    ) / 1000.0,
                    last_sent: None,
                    last_time: 0.0,
                    bound,
                }
            })
            .collect();
        self.current = vec![0; self.outputs.len()];
        self.refresh();
    }

    /// Forget what the device shows (use on connect): the next update is a full refresh.
    pub fn refresh(&mut self) {
        for r in &mut self.reports {
            r.last_sent = None;
        }
        self.last_vu = None;
    }

    /// Light every bound output (`true`) or return to normal (`false`).
    pub fn set_test(&mut self, on: bool) {
        self.test = on;
    }

    /// Raw `[[init]]` reports, to send right after connecting.
    pub fn init_reports(mapping: &HidMapping) -> Vec<OutReport> {
        mapping.init.iter().map(raw).collect()
    }

    /// Every bound output switched off, then the raw `[[shutdown]]` reports.
    pub fn all_off_reports(mapping: &HidMapping) -> Vec<OutReport> {
        let f = Self::new(mapping);
        let mut v = Vec::new();
        for i in 0..f.reports.len() {
            let Some(buf) = f.assemble(i, |_, o| o.off_value()) else { continue };
            if let Some(r) = f.reports.get(i) {
                v.push(OutReport { kind: r.kind, id: r.id, data: buf });
            }
        }
        v.extend(mapping.shutdown.iter().map(raw));
        v
    }

    fn assemble(&self, report: usize, value: impl Fn(usize, &OutMap) -> u32) -> Option<Vec<u8>> {
        let r = self.reports.get(report)?;
        let mut buf = r.base.clone();
        for &i in &r.bound {
            let o = self.outputs.get(i)?;
            // A field beyond the declared length is ignored rather than corrupting the report.
            o.field().insert(&mut buf, u64::from(value(i, o)));
        }
        Some(buf)
    }

    fn desired(&self, o: &OutMap, snap: &FeedbackSnapshot, now: f64) -> u32 {
        if self.test {
            return if o.state.is_level() { o.full_value() } else { o.on_value() };
        }
        match state_value(o.state, o.deck, o.index, snap, now) {
            StateValue::Lit(lit) => {
                if lit {
                    o.on_value()
                } else {
                    o.off_value()
                }
            }
            StateValue::Level(unit) => {
                let (lo, hi) = (f64::from(o.off_value()), f64::from(o.full_value()));
                (lo + f64::from(unit) * (hi - lo)).round().clamp(0.0, f64::from(u32::MAX)) as u32
            }
        }
    }

    /// Reports to send this frame: those whose assembled bytes changed (all of them after
    /// [`refresh`](Self::refresh)), no more often than their minimum interval. `now` is in
    /// seconds from any steady epoch.
    pub fn update(&mut self, snap: &FeedbackSnapshot, now: f64) -> Vec<OutReport> {
        let full = self.last_vu.is_none();
        let vu_due = full
            || now - self.last_vu.unwrap_or(0.0) >= VU_INTERVAL - 1e-9
            || now < self.last_vu.unwrap_or(0.0);
        for i in 0..self.outputs.len() {
            let Some(o) = self.outputs.get(i) else { continue };
            if o.state.is_level() && !vu_due {
                continue;
            }
            let v = self.desired(o, snap, now);
            if let Some(c) = self.current.get_mut(i) {
                *c = v;
            }
        }
        if vu_due {
            self.last_vu = Some(now);
        }
        let mut out = Vec::new();
        for ri in 0..self.reports.len() {
            let cur = &self.current;
            let Some(buf) = self.assemble(ri, |i, _| cur.get(i).copied().unwrap_or(0)) else { continue };
            let Some(r) = self.reports.get_mut(ri) else { continue };
            let due =
                r.last_sent.is_none() || now - r.last_time >= r.min_interval - 1e-9 || now < r.last_time;
            if due && r.last_sent.as_ref() != Some(&buf) {
                r.last_sent = Some(buf.clone());
                r.last_time = now;
                out.push(OutReport { kind: r.kind, id: r.id, data: buf });
            }
        }
        out
    }
}

fn raw(r: &crate::mapping::RawReport) -> OutReport {
    OutReport {
        kind: if r.feature { OutKind::Feature } else { OutKind::Output },
        id: r.report,
        data: r.data.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mapping::{DeviceMatch, RawReport};
    use djcraft_midi::feedback::DeckSnapshot;
    use djcraft_midi::OutputState;

    fn snap() -> FeedbackSnapshot {
        FeedbackSnapshot {
            decks: vec![DeckSnapshot { remaining_secs: f64::INFINITY, ..Default::default() }; 2],
            pads_playing: vec![false; 8],
            ..Default::default()
        }
    }

    fn mapping(outputs: Vec<OutMap>, specs: Vec<OutReportSpec>) -> HidMapping {
        HidMapping {
            name: "t".into(),
            device: DeviceMatch { vendor_id: Some(1), ..Default::default() },
            outputs,
            output_reports: specs,
            ..Default::default()
        }
    }

    fn spec(id: u8, length: usize) -> OutReportSpec {
        OutReportSpec { id, feature: false, length: Some(length), initial: vec![], min_interval_ms: Some(0) }
    }

    #[test]
    fn full_refresh_then_only_changed_reports_with_other_bits_preserved() {
        let m = mapping(
            vec![
                OutMap::bit(OutputState::Playing, Some(1), None, 2, 1, 0),
                OutMap::bit(OutputState::Playing, Some(2), None, 2, 1, 1),
                OutMap::bit(OutputState::Sync, Some(1), None, 3, 4, 7),
            ],
            vec![spec(2, 4), spec(3, 6)],
        );
        let mut f = HidFeedback::new(&m);
        let mut s = snap();
        let first = f.update(&s, 0.0);
        assert_eq!(first.len(), 2);
        let r2 = first.iter().find(|r| r.id == 2).unwrap();
        assert_eq!(r2.data, vec![2, 0, 0, 0]); // id byte set automatically
        assert!(f.update(&s, 0.1).is_empty());
        s.decks[1].playing = true;
        let sent = f.update(&s, 0.2);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].id, 2);
        assert_eq!(sent[0].data, vec![2, 0b10, 0, 0]);
        s.decks[0].playing = true;
        assert_eq!(f.update(&s, 0.3)[0].data, vec![2, 0b11, 0, 0]);
        assert!(f.update(&s, 0.4).is_empty());
        // Reconnect re-sends everything.
        f.refresh();
        assert_eq!(f.update(&s, 0.5).len(), 2);
        // Changing the mapping does too.
        f.set_mapping(&m);
        assert_eq!(f.update(&s, 0.6).len(), 2);
    }

    #[test]
    fn unnumbered_reports_do_not_get_an_id_and_initial_bytes_survive() {
        let mut sp = spec(0, 3);
        sp.initial = vec![0xA0, 0, 0xB0];
        let m = mapping(vec![OutMap::bit(OutputState::Shift, None, None, 0, 1, 2)], vec![sp]);
        let mut f = HidFeedback::new(&m);
        let mut s = snap();
        assert_eq!(f.update(&s, 0.0)[0].data, vec![0xA0, 0, 0xB0]);
        s.shift = true;
        assert_eq!(f.update(&s, 0.1)[0].data, vec![0xA0, 0b100, 0xB0]);
    }

    #[test]
    fn rate_limit_defers_but_does_not_lose_a_change() {
        let mut sp = spec(1, 2);
        sp.min_interval_ms = Some(50);
        let m = mapping(vec![OutMap::bit(OutputState::Recording, None, None, 1, 1, 0)], vec![sp]);
        let mut f = HidFeedback::new(&m);
        let mut s = snap();
        assert_eq!(f.update(&s, 0.0).len(), 1);
        s.recording = true;
        assert!(f.update(&s, 0.01).is_empty());
        let later = f.update(&s, 0.06);
        assert_eq!(later.len(), 1);
        assert_eq!(later[0].data[1], 1);
    }

    #[test]
    fn vu_maps_the_level_onto_the_raw_range_and_is_throttled() {
        let mut o = OutMap::bit(OutputState::Vu, Some(1), None, 1, 1, 0);
        o.bits = Some(8);
        o.max = Some(200);
        let m = mapping(vec![o], vec![spec(1, 2)]);
        let mut f = HidFeedback::new(&m);
        let mut s = snap();
        assert_eq!(f.update(&s, 0.0)[0].data[1], 0);
        s.decks[0].level = 1.0;
        // Inside the VU interval nothing is recomputed.
        assert!(f.update(&s, 0.005).is_empty());
        assert_eq!(f.update(&s, 0.05)[0].data[1], 200);
        s.decks[0].level = 0.1;
        let mid = f.update(&s, 0.1)[0].data[1];
        assert!(mid > 0 && mid < 200);
    }

    #[test]
    fn multi_byte_values_and_custom_on_off() {
        let mut o = OutMap::bit(OutputState::Loaded, Some(1), None, 1, 1, 0);
        o.bits = Some(16);
        o.on = Some(0x1234);
        o.off = 0x0001;
        let m = mapping(vec![o], vec![spec(1, 3)]);
        let mut f = HidFeedback::new(&m);
        let mut s = snap();
        assert_eq!(f.update(&s, 0.0)[0].data, vec![1, 1, 0]);
        s.decks[0].loaded = true;
        assert_eq!(f.update(&s, 0.1)[0].data, vec![1, 0x34, 0x12]);
    }

    #[test]
    fn length_defaults_to_the_bound_fields_and_a_field_outside_a_declared_length_is_ignored() {
        let m = mapping(vec![OutMap::bit(OutputState::Playing, Some(1), None, 0, 5, 0)], vec![]);
        let mut f = HidFeedback::new(&m);
        assert_eq!(f.update(&snap(), 0.0)[0].data.len(), 6);
        let m = mapping(vec![OutMap::bit(OutputState::Playing, Some(1), None, 0, 5, 0)], vec![spec(0, 2)]);
        let mut f = HidFeedback::new(&m);
        let mut s = snap();
        s.decks[0].playing = true;
        assert_eq!(f.update(&s, 0.0)[0].data, vec![0, 0]);
    }

    #[test]
    fn test_mode_lights_everything() {
        let m = mapping(vec![OutMap::bit(OutputState::Playing, Some(1), None, 1, 1, 3)], vec![spec(1, 2)]);
        let mut f = HidFeedback::new(&m);
        f.update(&snap(), 0.0);
        f.set_test(true);
        assert_eq!(f.update(&snap(), 0.1)[0].data[1], 0b1000);
        f.set_test(false);
        assert_eq!(f.update(&snap(), 0.2)[0].data[1], 0);
    }

    #[test]
    fn shutdown_turns_outputs_off_then_sends_raw_reports_and_init_is_raw() {
        let mut o = OutMap::bit(OutputState::Playing, Some(1), None, 1, 1, 0);
        o.on = Some(1);
        let mut m = mapping(vec![o], vec![spec(1, 2)]);
        m.init.push(RawReport { report: 9, feature: true, data: vec![9, 1] });
        m.shutdown.push(RawReport { report: 8, feature: false, data: vec![8, 0xFF] });
        let init = HidFeedback::init_reports(&m);
        assert_eq!(init.len(), 1);
        assert_eq!(init[0].kind, OutKind::Feature);
        let off = HidFeedback::all_off_reports(&m);
        assert_eq!(off.len(), 2);
        assert_eq!(off[0].data, vec![1, 0]);
        assert_eq!(off[1].id, 8);
    }
}
