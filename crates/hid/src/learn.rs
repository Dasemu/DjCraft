//! Helpers behind the "HID learn" tab: a live monitor that highlights the bytes and bits that
//! change, a learner that works out which report field a moved control is, and an output
//! "LED finder" that steps through candidate bits.
//!
//! Pure: everything takes observed reports (and a clock value) as arguments.

use crate::backend::{OutKind, OutReport, MAX_REPORT};
use crate::field::{wrapped_delta, Endian};
use crate::mapping::{Encoding, InputKind, InputMap, OutMap};
use djcraft_midi::OutputState;
use std::collections::BTreeSet;

/// How long a changed bit stays highlighted in the live view, in seconds.
pub const HIGHLIGHT_SECS: f64 = 0.8;
/// Most distinct report shapes (id and length) tracked at once.
const MAX_STREAMS: usize = 16;
/// Most values remembered per byte while learning.
const MAX_SEQ: usize = 512;

/// A stream is the set of reports sharing a first byte and a length.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamKey {
    /// First byte (the report id for a numbered report).
    pub first: u8,
    /// Report length.
    pub len: usize,
}

#[derive(Debug, Clone)]
struct MonStream {
    key: StreamKey,
    last: Vec<u8>,
    /// Per byte: bits that changed last, and when.
    changed: Vec<(u8, f64)>,
    count: u64,
}

/// Live view of incoming reports with change highlighting.
#[derive(Debug, Default, Clone)]
pub struct ReportMonitor {
    streams: Vec<MonStream>,
    latest: Option<usize>,
}

impl ReportMonitor {
    /// An empty monitor.
    pub fn new() -> Self {
        Self::default()
    }

    /// Record a report received at `now` (seconds from any steady epoch).
    pub fn observe(&mut self, report: &[u8], now: f64) {
        if report.is_empty() || report.len() > MAX_REPORT {
            return;
        }
        let key = StreamKey { first: report[0], len: report.len() };
        let idx = match self.streams.iter().position(|s| s.key == key) {
            Some(i) => i,
            None => {
                if self.streams.len() >= MAX_STREAMS {
                    self.streams.remove(0);
                }
                self.streams.push(MonStream {
                    key,
                    last: report.to_vec(),
                    changed: vec![(0, f64::NEG_INFINITY); report.len()],
                    count: 0,
                });
                self.streams.len() - 1
            }
        };
        if let Some(s) = self.streams.get_mut(idx) {
            s.count += 1;
            for (i, (old, new)) in s.last.iter().zip(report).enumerate() {
                if old != new {
                    if let Some(c) = s.changed.get_mut(i) {
                        *c = (old ^ new, now);
                    }
                }
            }
            s.last = report.to_vec();
        }
        self.latest = Some(idx);
    }

    /// The streams seen so far.
    pub fn streams(&self) -> Vec<(StreamKey, u64)> {
        self.streams.iter().map(|s| (s.key.clone(), s.count)).collect()
    }

    /// Index of the stream that received the latest report.
    pub fn latest(&self) -> Option<usize> {
        self.latest
    }

    /// Last bytes of a stream.
    pub fn bytes(&self, stream: usize) -> &[u8] {
        self.streams.get(stream).map_or(&[], |s| s.last.as_slice())
    }

    /// Bits of byte `i` that changed within [`HIGHLIGHT_SECS`] of `now`.
    pub fn recent_bits(&self, stream: usize, i: usize, now: f64) -> u8 {
        match self.streams.get(stream).and_then(|s| s.changed.get(i)) {
            Some((mask, t)) if now - t <= HIGHLIGHT_SECS && now >= *t => *mask,
            _ => 0,
        }
    }

    /// Last report of every stream (to seed a learner with the idle state).
    pub fn snapshot(&self) -> Vec<Vec<u8>> {
        self.streams.iter().map(|s| s.last.clone()).collect()
    }
}

/// What kind of control the user is teaching.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LearnKind {
    /// A button.
    Button,
    /// A fader or knob.
    Absolute,
    /// An endless encoder.
    Relative,
    /// A jog wheel.
    Jog,
}

#[derive(Debug, Clone, Default)]
struct ByteStat {
    min: u8,
    max: u8,
    distinct: BTreeSet<u8>,
    changes: u32,
    seq: Vec<u8>,
}

#[derive(Debug, Clone)]
struct LStream {
    key: StreamKey,
    prev: Vec<u8>,
    bytes: Vec<ByteStat>,
    /// The first change seen: (byte, xor mask, new value).
    first_change: Option<(usize, u8, u8)>,
}

impl LStream {
    fn new(report: &[u8]) -> Self {
        Self {
            key: StreamKey { first: report.first().copied().unwrap_or(0), len: report.len() },
            prev: report.to_vec(),
            bytes: report
                .iter()
                .map(|b| ByteStat {
                    min: *b,
                    max: *b,
                    distinct: BTreeSet::from([*b]),
                    changes: 0,
                    seq: vec![*b],
                })
                .collect(),
            first_change: None,
        }
    }

    fn total_changes(&self) -> u32 {
        self.bytes.iter().map(|b| b.changes).sum()
    }
}

/// Finds the report field behind a control the user moves.
#[derive(Debug, Clone)]
pub struct InputLearner {
    kind: LearnKind,
    numbered: bool,
    streams: Vec<LStream>,
    first_change_at: Option<f64>,
}

impl InputLearner {
    /// Start learning. `idle` is the monitor's snapshot, i.e. the state with every control at
    /// rest; `numbered` says the first byte of every report is a report id.
    pub fn new(kind: LearnKind, numbered: bool, idle: &[Vec<u8>]) -> Self {
        Self {
            kind,
            numbered,
            streams: idle
                .iter()
                .filter(|r| !r.is_empty() && r.len() <= MAX_REPORT)
                .map(|r| LStream::new(r))
                .collect(),
            first_change_at: None,
        }
    }

    /// Whether any change was seen yet.
    pub fn has_change(&self) -> bool {
        self.first_change_at.is_some()
    }

    /// Feed a report received at `now`.
    pub fn observe(&mut self, report: &[u8], now: f64) {
        if report.is_empty() || report.len() > MAX_REPORT {
            return;
        }
        let key = StreamKey { first: report[0], len: report.len() };
        let idx = match self.streams.iter().position(|s| s.key == key) {
            Some(i) => i,
            None => {
                if self.streams.len() >= MAX_STREAMS {
                    return;
                }
                self.streams.push(LStream::new(report));
                return;
            }
        };
        let Some(s) = self.streams.get_mut(idx) else { return };
        let mut changed_any = false;
        let skip = usize::from(self.numbered);
        for (i, (old, new)) in s.prev.clone().iter().zip(report).enumerate() {
            if i < skip {
                continue;
            }
            let Some(st) = s.bytes.get_mut(i) else { continue };
            if old != new {
                changed_any = true;
                st.changes += 1;
                if s.first_change.is_none() {
                    s.first_change = Some((i, old ^ new, *new));
                }
            }
            st.min = st.min.min(*new);
            st.max = st.max.max(*new);
            if st.distinct.len() < 64 {
                st.distinct.insert(*new);
            }
            if st.seq.len() < MAX_SEQ {
                st.seq.push(*new);
            }
        }
        s.prev = report.to_vec();
        if changed_any && self.first_change_at.is_none() {
            self.first_change_at = Some(now);
        }
    }

    /// Whether enough movement was collected to decide: buttons decide quickly, continuous
    /// controls need a moment to be moved through their range.
    pub fn ready(&self, now: f64) -> bool {
        let wait = if self.kind == LearnKind::Button { 0.2 } else { 1.0 };
        self.first_change_at.is_some_and(|t| now - t >= wait)
    }

    /// Work out the field. The returned input has the field geometry and kind filled in; the
    /// caller sets the action.
    pub fn propose(
        &self,
        action: &str,
        deck: Option<usize>,
        index: Option<usize>,
        value: Option<f64>,
    ) -> Result<InputMap, String> {
        let s = self
            .streams
            .iter()
            .filter(|s| s.total_changes() > 0)
            .max_by_key(|s| s.total_changes())
            .ok_or("Nothing changed: move or press the control")?;
        let report = self.numbered.then_some(s.key.first);
        let mut m = InputMap::button(action, deck, report, 0, 0);
        m.index = index;
        m.value = value;
        match self.kind {
            LearnKind::Button => {
                let (byte, xor, new) = s.first_change.ok_or("Nothing changed: press the button")?;
                // Several bits flipping together is a multi-bit control, not a button; the lowest
                // one is the best guess, the live view shows the rest.
                let bit = xor.trailing_zeros() as u8;
                m.byte = byte;
                m.bit = bit;
                m.invert = new >> bit & 1 == 0;
                Ok(m)
            }
            LearnKind::Absolute => {
                let (byte, bits, endian) = self.pick_field(s, false)?;
                let (lo, hi) = observed_range(s, byte, bits, endian);
                let full = (1i64 << bits) - 1;
                if hi - lo < (full / 16).max(2) {
                    return Err("Move the control through its whole range".into());
                }
                m.kind = InputKind::Absolute;
                m.byte = byte;
                m.bits = Some(bits);
                m.endian = endian;
                // Snap near-end values to the true ends so slightly lazy sweeps still reach 0 and 1.
                let snap = (full / 64).max(1);
                m.min = Some(if lo <= snap { 0 } else { lo });
                m.max = Some(if hi >= full - snap { full } else { hi });
                Ok(m)
            }
            LearnKind::Relative | LearnKind::Jog => {
                let (byte, bits, endian) = self.pick_field(s, true)?;
                m.kind = if self.kind == LearnKind::Jog { InputKind::Jog } else { InputKind::Relative };
                m.byte = byte;
                m.bits = Some(bits);
                m.endian = endian;
                let st = s.bytes.get(byte).ok_or("internal error: byte out of range")?;
                if bits == 8 && looks_like_delta(st) {
                    m.encoding = Encoding::Delta;
                    m.signed = true;
                }
                Ok(m)
            }
        }
    }

    /// Choose byte offset, width and endianness of the field that moved.
    fn pick_field(&self, s: &LStream, counter: bool) -> Result<(usize, u8, Endian), String> {
        let skip = usize::from(self.numbered);
        let candidates = s.bytes.iter().enumerate().filter(|(i, b)| *i >= skip && b.changes > 0);
        let score = |b: &ByteStat| if counter { b.changes } else { b.distinct.len() as u32 };
        let (best, st) = candidates
            .max_by_key(|(i, b)| (score(b), b.changes, std::cmp::Reverse(*i)))
            .ok_or("Nothing changed: move the control")?;
        if !counter && st.distinct.len() < 3 {
            return Err("Move the control through its whole range".into());
        }
        // A neighbouring byte that changes less often is the high byte of a wider field.
        let lsb_hits = st.changes;
        let more_significant =
            |idx: usize| s.bytes.get(idx).filter(|n| n.changes > 0 && n.changes < lsb_hits);
        let next = more_significant(best + 1);
        let prev = if best > skip { more_significant(best - 1) } else { None };
        match (next, prev) {
            (Some(hi), _) => Ok((best, width_for(hi.max), Endian::Little)),
            (None, Some(hi)) => Ok((best - 1, width_for(hi.max), Endian::Big)),
            (None, None) => Ok((best, 8, Endian::Little)),
        }
    }
}

/// Field width for a 2-byte value whose high byte reached `high_max`.
fn width_for(high_max: u8) -> u8 {
    match high_max {
        0..=0x03 => 10,
        0x04..=0x0F => 12,
        0x10..=0x3F => 14,
        _ => 16,
    }
}

/// Smallest and largest value the field took while learning.
fn observed_range(s: &LStream, byte: usize, bits: u8, endian: Endian) -> (i64, i64) {
    if bits <= 8 {
        return s.bytes.get(byte).map_or((0, 0), |b| (i64::from(b.min), i64::from(b.max)));
    }
    // Wide fields: replay the remembered sequences of both bytes (they were recorded per
    // report, so index k of each is the same report).
    let (Some(a), Some(b)) = (s.bytes.get(byte), s.bytes.get(byte + 1)) else { return (0, 0) };
    let (mut lo, mut hi) = (i64::MAX, i64::MIN);
    for (x, y) in a.seq.iter().zip(&b.seq) {
        let v = match endian {
            Endian::Little => i64::from(*x) | i64::from(*y) << 8,
            Endian::Big => i64::from(*x) << 8 | i64::from(*y),
        } & ((1i64 << bits) - 1);
        lo = lo.min(v);
        hi = hi.max(v);
    }
    if lo > hi {
        (0, 0)
    } else {
        (lo, hi)
    }
}

/// A byte that returns to zero between a few small signed steps is a delta encoder; a counter
/// holds its value and visits many.
fn looks_like_delta(b: &ByteStat) -> bool {
    let small = |v: u8| v <= 8 || v >= 0xF8;
    b.seq.contains(&0)
        && b.distinct.len() <= 8
        && b.distinct.iter().all(|v| small(*v))
        && {
            // A counter that merely sits near 0 would also pass; require step-like behaviour: more
            // than half of the samples are exactly 0 or the value changes sign.
            b.seq.iter().filter(|v| **v == 0).count() * 3 >= b.seq.len()
        }
        && b.seq.windows(2).all(|w| wrapped_delta(u64::from(w[0]), u64::from(w[1]), 8).abs() <= 16)
}

/// Steps through candidate output bits so the user can tell which one lights an LED.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LedFinder {
    /// Report id (0 = unnumbered).
    pub report: u8,
    /// Total report length.
    pub length: usize,
    /// Send as a feature report.
    pub feature: bool,
    pos: usize,
}

impl LedFinder {
    /// Start at the first data bit. `length` is capped to the report limit.
    pub fn new(report: u8, length: usize, feature: bool) -> Self {
        let length = length.clamp(1, MAX_REPORT);
        let mut f = Self { report, length, feature, pos: 0 };
        f.pos = f.first_bit();
        f
    }

    fn first_bit(&self) -> usize {
        if self.report != 0 {
            8
        } else {
            0
        }
    }

    fn bit_count(&self) -> usize {
        self.length * 8
    }

    /// The bit currently lit: `(byte, bit)`.
    pub fn candidate(&self) -> (usize, u8) {
        (self.pos / 8, (self.pos % 8) as u8)
    }

    /// Move to the next bit (wraps around).
    pub fn next(&mut self) {
        self.pos = if self.pos + 1 >= self.bit_count() { self.first_bit() } else { self.pos + 1 };
    }

    /// Move to the previous bit (wraps around).
    pub fn prev(&mut self) {
        self.pos =
            if self.pos <= self.first_bit() { self.bit_count().saturating_sub(1) } else { self.pos - 1 };
    }

    /// Skip to the first bit of the next byte.
    pub fn next_byte(&mut self) {
        let next = (self.pos / 8 + 1) * 8;
        self.pos = if next >= self.bit_count() { self.first_bit() } else { next };
    }

    fn blank(&self) -> Vec<u8> {
        let mut d = vec![0u8; self.length];
        if self.report != 0 {
            if let Some(b) = d.first_mut() {
                *b = self.report;
            }
        }
        d
    }

    fn report_with(&self, data: Vec<u8>) -> OutReport {
        OutReport {
            kind: if self.feature { OutKind::Feature } else { OutKind::Output },
            id: self.report,
            data,
        }
    }

    /// Report with only the candidate bit set.
    pub fn lit_report(&self) -> OutReport {
        let mut d = self.blank();
        let (byte, bit) = self.candidate();
        if let Some(b) = d.get_mut(byte) {
            *b |= 1 << bit;
        }
        self.report_with(d)
    }

    /// Report with every bit clear.
    pub fn dark_report(&self) -> OutReport {
        self.report_with(self.blank())
    }

    /// The binding for the candidate bit.
    pub fn binding(&self, state: OutputState, deck: Option<usize>, index: Option<usize>) -> OutMap {
        let (byte, bit) = self.candidate();
        OutMap::bit(state, deck, index, self.report, byte, bit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const IDLE: [u8; 6] = [0, 0, 0, 0, 0, 0];

    fn learner(kind: LearnKind) -> InputLearner {
        InputLearner::new(kind, false, &[IDLE.to_vec()])
    }

    fn feed(l: &mut InputLearner, reports: &[[u8; 6]]) {
        for (i, r) in reports.iter().enumerate() {
            l.observe(r, i as f64 * 0.01);
        }
    }

    #[test]
    fn monitor_highlights_only_recent_changes_and_tracks_streams() {
        let mut m = ReportMonitor::new();
        m.observe(&[1, 0, 0], 0.0);
        m.observe(&[1, 0b100, 0], 1.0);
        assert_eq!(m.recent_bits(0, 1, 1.1), 0b100);
        assert_eq!(m.recent_bits(0, 2, 1.1), 0);
        assert_eq!(m.recent_bits(0, 1, 1.0 + HIGHLIGHT_SECS + 0.1), 0);
        m.observe(&[2, 9], 1.2);
        assert_eq!(m.streams().len(), 2);
        assert_eq!(m.latest(), Some(1));
        assert_eq!(m.bytes(0), &[1, 0b100, 0]);
        // Hostile input: empty and oversized reports are ignored, bad indices are harmless.
        m.observe(&[], 2.0);
        m.observe(&vec![0u8; MAX_REPORT + 1], 2.0);
        assert_eq!(m.recent_bits(99, 99, 2.0), 0);
        assert!(m.bytes(99).is_empty());
    }

    #[test]
    fn button_press_finds_its_bit_and_polarity() {
        let mut l = learner(LearnKind::Button);
        feed(&mut l, &[[0, 0, 0, 0b0001_0000, 0, 0], [0; 6]]);
        let m = l.propose("play", Some(1), None, None).unwrap();
        assert_eq!((m.byte, m.bit, m.invert, m.kind), (3, 4, false, InputKind::Button));
        // An idle-high (active low) button seeded from a monitor snapshot reads inverted.
        let mut l = InputLearner::new(LearnKind::Button, false, &[vec![0, 0xFF, 0]]);
        l.observe(&[0, 0xFB, 0], 0.0);
        let m = l.propose("play", Some(1), None, None).unwrap();
        assert_eq!((m.byte, m.bit, m.invert), (1, 2, true));
    }

    #[test]
    fn nothing_moved_is_an_error_not_a_guess() {
        let l = learner(LearnKind::Button);
        assert!(l.propose("play", None, None, None).is_err());
        assert!(!l.has_change());
        let mut l = learner(LearnKind::Absolute);
        feed(&mut l, &[IDLE, IDLE]);
        assert!(l.propose("volume", None, None, None).is_err());
    }

    #[test]
    fn a_numbered_report_id_is_excluded_from_analysis_and_recorded() {
        let mut l = InputLearner::new(LearnKind::Button, true, &[vec![7, 0, 0]]);
        l.observe(&[7, 0, 0b10], 0.0);
        let m = l.propose("cue", Some(1), None, None).unwrap();
        assert_eq!((m.report, m.byte, m.bit), (Some(7), 2, 1));
    }

    #[test]
    fn eight_bit_fader_is_found_with_its_calibrated_range() {
        let mut l = learner(LearnKind::Absolute);
        let sweep: Vec<[u8; 6]> = (0..=255u16).step_by(5).map(|v| [0, 0, v as u8, 0, 0, 0]).collect();
        feed(&mut l, &sweep);
        let m = l.propose("volume", Some(1), None, None).unwrap();
        assert_eq!((m.kind, m.byte, m.width()), (InputKind::Absolute, 2, 8));
        assert_eq!((m.min, m.max), (Some(0), Some(255)));
        // A sweep that only covers part of the travel is calibrated to what was seen.
        let mut l = InputLearner::new(LearnKind::Absolute, false, &[vec![0, 0, 40, 0, 0, 0]]);
        let part: Vec<[u8; 6]> = (40..=200u16).step_by(4).map(|v| [0, 0, v as u8, 0, 0, 0]).collect();
        feed(&mut l, &part);
        let m = l.propose("volume", Some(1), None, None).unwrap();
        assert_eq!((m.min, m.max), (Some(40), Some(200)));
    }

    #[test]
    fn a_barely_moved_fader_is_asked_to_move_further() {
        let mut l = learner(LearnKind::Absolute);
        feed(&mut l, &[[0, 0, 1, 0, 0, 0], [0, 0, 2, 0, 0, 0], [0, 0, 3, 0, 0, 0]]);
        assert!(l.propose("volume", None, None, None).unwrap_err().contains("whole range"));
    }

    #[test]
    fn a_wide_fader_is_found_as_one_field_with_the_right_byte_order() {
        // 14-bit little endian at bytes 1..3: low byte changes constantly, high byte rarely.
        let mut l = learner(LearnKind::Absolute);
        let sweep: Vec<[u8; 6]> =
            (0..=0x3FFFu32).step_by(97).map(|v| [0, (v & 0xFF) as u8, (v >> 8) as u8, 0, 0, 0]).collect();
        feed(&mut l, &sweep);
        let m = l.propose("tempo", Some(1), None, None).unwrap();
        assert_eq!((m.byte, m.width(), m.endian), (1, 14, Endian::Little));
        assert_eq!(m.min, Some(0));
        // Big endian 16-bit: the high byte comes first.
        let mut l = learner(LearnKind::Absolute);
        let sweep: Vec<[u8; 6]> =
            (0..=0xFFFFu32).step_by(37).map(|v| [0, 0, (v >> 8) as u8, (v & 0xFF) as u8, 0, 0]).collect();
        feed(&mut l, &sweep);
        let m = l.propose("tempo", Some(1), None, None).unwrap();
        assert_eq!((m.byte, m.width(), m.endian), (2, 16, Endian::Big));
    }

    #[test]
    fn counters_and_delta_encoders_are_told_apart() {
        let mut l = learner(LearnKind::Relative);
        let turn: Vec<[u8; 6]> = (0..40u16).map(|v| [0, 0, 0, ((v * 3 + 200) % 256) as u8, 0, 0]).collect();
        feed(&mut l, &turn);
        let m = l.propose("browse", None, None, None).unwrap();
        assert_eq!((m.kind, m.byte, m.encoding), (InputKind::Relative, 3, Encoding::Counter));
        let mut l = learner(LearnKind::Jog);
        let steps = [1u8, 0, 1, 0, 2, 0, 0xFF, 0, 0xFF, 0, 1, 0];
        let reports: Vec<[u8; 6]> = steps.iter().map(|s| [0, 0, 0, 0, *s, 0]).collect();
        feed(&mut l, &reports);
        let m = l.propose("jog", Some(1), None, None).unwrap();
        assert_eq!((m.kind, m.byte, m.encoding), (InputKind::Jog, 4, Encoding::Delta));
    }

    #[test]
    fn a_16_bit_jog_counter_is_recognised_across_its_low_byte_wrap() {
        let mut l = learner(LearnKind::Jog);
        let reports: Vec<[u8; 6]> =
            (0..800u32).map(|v| [0, (v & 0xFF) as u8, (v >> 8) as u8, 0, 0, 0]).collect();
        feed(&mut l, &reports);
        let m = l.propose("jog", Some(1), None, None).unwrap();
        assert_eq!((m.byte, m.width(), m.endian), (1, 10, Endian::Little));
    }

    #[test]
    fn ready_waits_longer_for_continuous_controls() {
        let mut b = learner(LearnKind::Button);
        b.observe(&[0, 1, 0, 0, 0, 0], 0.0);
        assert!(!b.ready(0.0) && b.ready(0.3));
        let mut a = learner(LearnKind::Absolute);
        a.observe(&[0, 1, 0, 0, 0, 0], 0.0);
        assert!(!a.ready(0.3) && a.ready(1.2));
    }

    #[test]
    fn learner_survives_hostile_reports() {
        let mut l = learner(LearnKind::Absolute);
        l.observe(&[], 0.0);
        l.observe(&vec![1u8; MAX_REPORT + 5], 0.0);
        for n in 1..40usize {
            l.observe(&vec![(n * 7) as u8; n], n as f64);
        }
        let _ = l.propose("volume", None, None, None);
    }

    #[test]
    fn led_finder_walks_every_data_bit_and_builds_the_binding() {
        let mut f = LedFinder::new(2, 3, false);
        assert_eq!(f.candidate(), (1, 0)); // skips the id byte
        assert_eq!(f.lit_report().data, vec![2, 1, 0]);
        f.next();
        assert_eq!(f.lit_report().data, vec![2, 2, 0]);
        f.next_byte();
        assert_eq!(f.candidate(), (2, 0));
        let b = f.binding(OutputState::Playing, Some(1), None);
        assert_eq!((b.report, b.byte, b.bit), (2, 2, 0));
        f.next_byte(); // wraps to the first data bit
        assert_eq!(f.candidate(), (1, 0));
        f.prev(); // and backwards to the very last bit
        assert_eq!(f.candidate(), (2, 7));
        assert_eq!(f.dark_report().data, vec![2, 0, 0]);
        // Unnumbered report: bit 0 of byte 0 is a candidate and no id is written.
        let f = LedFinder::new(0, 2, true);
        assert_eq!(f.lit_report().data, vec![1, 0]);
        assert_eq!(f.lit_report().kind, OutKind::Feature);
        // A length of zero or a huge one is clamped.
        assert_eq!(LedFinder::new(0, 0, false).dark_report().data.len(), 1);
        assert_eq!(LedFinder::new(0, usize::MAX, false).dark_report().data.len(), MAX_REPORT);
    }
}
