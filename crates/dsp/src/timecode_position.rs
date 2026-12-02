//! The DjCraft timecode signal: a stereo quadrature carrier that also carries the
//! absolute position, specified openly in `docs/DVS.md` ("The DjCraft timecode signal").
//!
//! # Signal (version 1)
//!
//! * Carrier: `L = A(φ)·cos φ`, `R = A(φ)·sin φ` with φ the carrier phase; 2000 cycles per
//!   second at nominal speed ([`CARRIER_HZ`]). Playing forwards φ increases (left leads right),
//!   so speed and direction decode exactly as with any quadrature timecode.
//! * Position code: carrier cycle `k` (`2πk ≤ φ < 2π(k+1)`) carries bit `a_k` of a binary
//!   maximal-length sequence (m-sequence) of degree 24, period 2²⁴ − 1, defined by
//!   `a_{k+24} = a_k ⊕ a_{k+17} ⊕ a_{k+22} ⊕ a_{k+23}` (characteristic polynomial
//!   `x²⁴ + x²³ + x²² + x¹⁷ + 1`) and `a_0 … a_23 = 1`. Any 24 consecutive bits occur exactly
//!   once per period, so a window of 24 bits names its position.
//! * Modulation: amplitude keying of both channels together. A `1` bit has amplitude 1, a `0`
//!   bit [`ZERO_LEVEL`] (0.75); the change from one cycle's level to the next is a raised-cosine
//!   ramp over φ ∈ [2πk − π/4, 2πk + π/4] (a quarter of a cycle centred on the cycle
//!   boundary), so the waveform has no steps. The envelope is a function of the phase, not of
//!   time: playing the signal at another speed only scales it in time.
//! * Position: record time = (cycle index + fraction of the cycle) / 2000 Hz at nominal speed.
//!   The first [`LEAD_IN_SECS`] are the lead-in (track position = record time − lead-in).
//!
//! # Sources
//!
//! * Maximal-length sequences and their window property: S. W. Golomb, *Shift Register
//!   Sequences* (1967; rev. ed. Aegean Park Press 1982), ch. III; the "de Bruijn-like" window
//!   property is the run/window postulate R-3 there. The primitive trinomials/pentanomials in
//!   Xilinx application note XAPP052 (P. Alfke, 1996) list taps 24, 23, 22, 17 for 24 bits;
//!   the test `sequence_has_maximal_period` checks the period here rather than trusting a table.
//! * Amplitude-shift keying and decision-directed level tracking: J. G. Proakis and M. Salehi,
//!   *Digital Communications*, 5th ed., §4.3 and §6.2.
//! * Index by "baby-step giant-step" (D. Shanks, 1971; any number-theory text, e.g. Menezes,
//!   van Oorschot, Vanstone, *Handbook of Applied Cryptography*, §3.6.2): a table of every
//!   256th state, and up to 255 forward steps from the received window to a table entry.
//!
//! Nothing here is taken from any other timecode product; the position codes of commercial
//! control records are not decoded (they are not publicly specified).
//!
//! Everything on the audio thread (`PositionDecoder::process`, [`CodeGenerator::next`]) is
//! real-time safe: the index is built once, outside the audio thread, by
//! [`PositionIndex::global`] (called from `TimecodeDecoder::new`).

use std::f64::consts::{PI, TAU};
use std::sync::OnceLock;

/// Carrier frequency at nominal speed (33⅓ rpm reference), Hz. One code bit per cycle.
pub const CARRIER_HZ: f64 = 2000.0;
/// Degree of the m-sequence: a window of this many bits identifies a position.
pub const DEGREE: u32 = 24;
/// Period of the sequence in bits (carrier cycles): 2²⁴ − 1 ≈ 139.8 minutes at nominal speed.
pub const PERIOD: u32 = (1 << DEGREE) - 1;
const MASK: u32 = PERIOD;
/// Shift-register state at bit 0 (`a_0 … a_23` = 1).
pub const INITIAL_STATE: u32 = MASK;
/// Amplitude of a `0` bit relative to a `1` bit.
pub const ZERO_LEVEL: f32 = 0.75;
/// Half width of the amplitude ramp around each cycle boundary (radians of carrier phase).
pub const RAMP: f64 = PI / 4.0;
/// Peak level of a `1` bit in generated files (−6 dBFS).
pub const PEAK: f32 = 0.5;
/// Lead-in: record time before the track starts.
pub const LEAD_IN_SECS: f64 = 2.0;
/// Longest signal the generator writes (the sequence lasts ≈ 139.8 minutes).
pub const MAX_MINUTES: u32 = 120;
/// Highest cycle index a decoder accepts (a lock beyond it is treated as a false lock).
pub const MAX_CYCLES: i64 = MAX_MINUTES as i64 * 60 * CARRIER_HZ as i64;
/// Bits that must match beyond the 24-bit window before a position is reported.
pub const LOCK_BITS: u32 = 24;
/// Errors among the last 32 checked bits that end a lock.
const UNLOCK_ERRORS: u32 = 8;
/// Bits after which the confidence reaches 1.
const FULL_CONFIDENCE_BITS: u32 = 64;
/// Giant step of the index (every `GIANT`-th state is stored).
const GIANT: u32 = 256;
/// Decoder cycles remembered.
const RING: usize = 256;
/// Level-tracking and contrast smoothing.
const LEVEL_A: f32 = 1.0 / 8.0;
const CONTRAST_A: f32 = 1.0 / 16.0;
/// Distance (radians) between the sampling quarter's centre and the point opposite the
/// level change beyond which the sampling quarter moves (a quarter is ±45° wide).
const SWITCH_ANGLE: f64 = PI / 3.0;
/// Bits among the last 8 that may disagree while a position is still reported.
const REPORT_ERRORS: u32 = 1;
/// Fresh bits collected after a turnaround, click, dropout or bit errors before the lock is
/// confirmed (or moved by a few cycles, or given up).
const REVERIFY_BITS: u32 = 16;
/// Fresh bits after which an ambiguous re-verification gives up the lock.
const REVERIFY_GIVE_UP: u32 = 48;
/// Radius (relative to its running mean) outside which a sample counts as a click/dropout.
const ANOMALY_LOW: f32 = 0.45;
const ANOMALY_HIGH: f32 = 1.8;
/// Largest spread (coefficient of variation) of the radius within a sampling quarter.
const QUARTER_CV: f32 = 0.08;
/// Largest cycle slip (in cycles) repaired without a new lock. At a turnaround, the
/// AC-coupled input loses the carrier phase while the record stands still, so the phase
/// tracker may come out a cycle early or late; clicks and dropouts do the same.
const MAX_SLIP: i64 = 8;
const QUARTER: f64 = PI / 2.0;
const OCTANT: f64 = PI / 4.0;

/// Next shift-register state (bits `k+1 … k+24` from bits `k … k+23`; bit `i` = `a_{k+i}`).
#[inline]
pub fn step_forward(s: u32) -> u32 {
    let nb = (s ^ (s >> 17) ^ (s >> 22) ^ (s >> 23)) & 1;
    (s >> 1) | (nb << (DEGREE - 1))
}

/// Previous shift-register state.
#[inline]
pub fn step_back(s: u32) -> u32 {
    let pb = ((s >> 23) ^ (s >> 16) ^ (s >> 21) ^ (s >> 22)) & 1;
    ((s << 1) & MASK) | pb
}

/// Lookup from a 24-bit window to its position in the sequence.
pub struct PositionIndex {
    /// State at bit `j·GIANT`.
    by_index: Vec<u32>,
    /// `(state, bit index)` sorted by state.
    sorted: Vec<(u32, u32)>,
}

impl std::fmt::Debug for PositionIndex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PositionIndex").field("entries", &self.sorted.len()).finish()
    }
}

impl PositionIndex {
    /// The shared index, built on first use (≈ 16.7 M register steps, 768 KiB). Call it
    /// outside the audio thread before decoding.
    pub fn global() -> &'static PositionIndex {
        static INDEX: OnceLock<PositionIndex> = OnceLock::new();
        INDEX.get_or_init(Self::build)
    }

    fn build() -> Self {
        let entries = (PERIOD as usize).div_ceil(GIANT as usize);
        let mut by_index = Vec::with_capacity(entries);
        let mut s = INITIAL_STATE;
        for i in 0..PERIOD {
            if i % GIANT == 0 {
                by_index.push(s);
            }
            s = step_forward(s);
        }
        let mut sorted: Vec<(u32, u32)> =
            by_index.iter().enumerate().map(|(j, &s)| (s, j as u32 * GIANT)).collect();
        sorted.sort_unstable();
        Self { by_index, sorted }
    }

    /// Bit index of the window `state` (bit `i` = `a_{index+i}`); `None` for the all-zero
    /// window, which never occurs. Bounded: at most 255 steps and binary searches.
    pub fn lookup(&self, state: u32) -> Option<u32> {
        let mut s = state & MASK;
        if s == 0 {
            return None;
        }
        for t in 0..GIANT {
            if let Ok(i) = self.sorted.binary_search_by_key(&s, |e| e.0) {
                let base = self.sorted.get(i)?.1;
                return Some((base + PERIOD - t) % PERIOD);
            }
            s = step_forward(s);
        }
        None
    }

    /// Shift-register state at bit `index` (bits `index … index+23`).
    pub fn state_at(&self, index: u32) -> u32 {
        let index = index % PERIOD;
        let mut s = self.by_index.get((index / GIANT) as usize).copied().unwrap_or(INITIAL_STATE);
        for _ in 0..index % GIANT {
            s = step_forward(s);
        }
        s
    }
}

/// Reads sequence bits near a moving position by stepping the register.
#[derive(Debug, Clone, Copy)]
struct Cursor {
    index: i64,
    state: u32,
}

impl Cursor {
    fn at(idx: &PositionIndex, index: i64) -> Cursor {
        let i = index.clamp(0, PERIOD as i64 - 1);
        Cursor { index: i, state: idx.state_at(i as u32) }
    }

    /// Bit `a_k`, or `None` outside the sequence.
    fn bit(&mut self, idx: &PositionIndex, k: i64) -> Option<u8> {
        if !(0..PERIOD as i64).contains(&k) {
            return None;
        }
        let d = k - self.index;
        let width = DEGREE as i64;
        if (width..width + 512).contains(&d) {
            while k - self.index >= width {
                self.state = step_forward(self.state);
                self.index += 1;
            }
        } else if (-512..0).contains(&d) {
            while self.index > k {
                self.state = step_back(self.state);
                self.index -= 1;
            }
        } else if !(0..width).contains(&d) {
            *self = Cursor::at(idx, k);
        }
        Some(((self.state >> (k - self.index)) & 1) as u8)
    }
}

/// How the input pair relates to the signal as specified, found from the position code.
/// "Reversed" wirings turn forward play into apparent reverse play.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wiring {
    /// As specified.
    Normal,
    /// Both channels inverted (harmless: works as is).
    BothInverted,
    /// The carrier is a quarter cycle off: channels swapped with one of them inverted, or a
    /// strong phase shift in the input chain. Works as is.
    QuarterTurn,
    /// The right channel is inverted (reverses the direction).
    RightInverted,
    /// The left channel is inverted (reverses the direction).
    LeftInverted,
    /// Left and right are swapped (reverses the direction).
    Swapped,
    /// Swapped and both inverted (reverses the direction).
    SwappedBothInverted,
}

impl Wiring {
    fn from_parts(reversed: bool, quadrant: u8) -> Wiring {
        match (reversed, quadrant % 4) {
            (false, 0) => Wiring::Normal,
            (false, 2) => Wiring::BothInverted,
            (false, _) => Wiring::QuarterTurn,
            (true, 0) => Wiring::RightInverted,
            (true, 1) => Wiring::Swapped,
            (true, 2) => Wiring::LeftInverted,
            (true, _) => Wiring::SwappedBothInverted,
        }
    }

    /// Whether the wiring reverses the apparent direction.
    pub fn reversed(self) -> bool {
        matches!(
            self,
            Wiring::RightInverted | Wiring::LeftInverted | Wiring::Swapped | Wiring::SwappedBothInverted
        )
    }

    /// Stable identifier (automation output).
    pub fn id(self) -> &'static str {
        match self {
            Wiring::Normal => "normal",
            Wiring::BothInverted => "both_inverted",
            Wiring::QuarterTurn => "quarter_turn",
            Wiring::RightInverted => "right_inverted",
            Wiring::LeftInverted => "left_inverted",
            Wiring::Swapped => "swapped",
            Wiring::SwappedBothInverted => "swapped_both_inverted",
        }
    }

    /// A sentence for the user.
    pub fn describe(self) -> &'static str {
        match self {
            Wiring::Normal => "Channels are wired correctly.",
            Wiring::BothInverted => "Both channels are inverted. This works as it is.",
            Wiring::QuarterTurn => {
                "The carrier is a quarter turn off (channels swapped with one inverted, or a strong phase shift). This works as it is."
            }
            Wiring::RightInverted => {
                "The right channel is inverted. Absolute mode corrects the direction; enable Invert phase so relative mode plays the right way too."
            }
            Wiring::LeftInverted => {
                "The left channel is inverted. Absolute mode corrects the direction; enable Invert phase so relative mode plays the right way too."
            }
            Wiring::Swapped => {
                "Left and right are swapped. Absolute mode corrects the direction; enable Swap L/R so relative mode plays the right way too."
            }
            Wiring::SwappedBothInverted => {
                "Left and right are swapped and inverted. Absolute mode corrects the direction; enable Swap L/R so relative mode plays the right way too."
            }
        }
    }
}

/// State of absolute-position decoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PositionStatus {
    /// The timecode format has no position code.
    Unsupported,
    /// No carrier.
    NoSignal,
    /// Carrier present, position not (yet) known: relative mode applies.
    Searching,
    /// Position known.
    Locked,
}

impl PositionStatus {
    /// Stable identifier (automation output).
    pub fn id(self) -> &'static str {
        match self {
            PositionStatus::Unsupported => "unsupported",
            PositionStatus::NoSignal => "no_signal",
            PositionStatus::Searching => "searching",
            PositionStatus::Locked => "locked",
        }
    }
}

/// One position hypothesis: decoder cycle `c` is record cycle `off + c` (or `off − c` when
/// the wiring reverses the direction).
#[derive(Debug, Clone, Copy)]
struct Hyp {
    reversed: bool,
    off: i64,
    cursor: Cursor,
    /// Decoder cycles known to agree (window plus verified bits).
    span: Option<(i64, i64)>,
    /// Bits verified outside the original window.
    verified: u32,
    /// Bits needed before the hypothesis becomes a lock.
    need: u32,
    /// Recent check results (1 = mismatch), newest in bit 0.
    errors: u32,
}

impl Hyp {
    fn record(&self, c: i64) -> i64 {
        if self.reversed {
            self.off - c
        } else {
            c + self.off
        }
    }

    fn expect(&mut self, idx: &PositionIndex, c: i64) -> Option<u8> {
        let r = self.record(c);
        if !(0..=MAX_CYCLES).contains(&r) {
            return None;
        }
        self.cursor.bit(idx, r)
    }

    /// Note a matching bit at decoder cycle `c`; returns whether it was new evidence.
    fn extend(&mut self, c: i64) -> bool {
        match self.span {
            None => {
                self.span = Some((c, c));
                true
            }
            Some((lo, hi)) if c > hi => {
                self.span = Some((lo, c));
                c - hi <= 4
            }
            Some((lo, hi)) if c < lo => {
                self.span = Some((c, hi));
                lo - c <= 4
            }
            Some(_) => false,
        }
    }
}

/// Absolute-position decoder for the DjCraft timecode signal. Fed per sample by
/// `TimecodeDecoder` with the unwrapped carrier phase and the normalised radius.
#[derive(Debug, Clone)]
pub struct PositionDecoder {
    index: &'static PositionIndex,
    signal: bool,
    phase: f64,
    /// Current quarter (`floor((Φ + π/4) / (π/2))`) and the radius accumulated in it.
    quarter: Option<i64>,
    acc: f32,
    acc2: f32,
    acc_n: u32,
    /// The current quarter saw a click, dropout or filter transient.
    acc_bad: bool,
    /// Octant (`floor((Φ + π/8) / (π/4))`) and its accumulated radius, for the contrast.
    octant: Option<i64>,
    oacc: f32,
    oacc_n: u32,
    /// Quarter (0..4) whose mean radius decides the cycle's bit.
    sample_bin: u8,
    /// How clearly each octant separates `1` from `0` (low where the level changes).
    contrast: [f32; 8],
    contrast_n: u32,
    since_switch: u32,
    /// Running mean radius (normalises the level before decisions).
    norm: f32,
    /// The lock must be re-verified on fresh bits (after a turnaround, anomaly or errors);
    /// counts the fresh bits collected so far.
    reverify: Option<u32>,
    /// Direction of the last quarter step (+1 / −1).
    last_step: i64,
    /// Decision levels of `1` and `0` bits (relative to `norm`).
    m1: f32,
    m0: f32,
    init_n: u32,
    init_max: f32,
    init_min: f32,
    ring_cycle: [i64; RING],
    ring_bit: [u8; RING],
    cands: [Option<Hyp>; 3],
    lock: Option<Hyp>,
    wiring: Option<Wiring>,
    locks: u32,
    slips: u32,
    bit_errors: u64,
    bits: u64,
}

impl Default for PositionDecoder {
    fn default() -> Self {
        Self::new()
    }
}

impl PositionDecoder {
    /// A decoder using the shared index (builds it on first use: not on the audio thread).
    pub fn new() -> Self {
        Self {
            index: PositionIndex::global(),
            signal: false,
            phase: 0.0,
            quarter: None,
            acc: 0.0,
            acc2: 0.0,
            acc_n: 0,
            acc_bad: false,
            octant: None,
            oacc: 0.0,
            oacc_n: 0,
            sample_bin: 2,
            contrast: [1.0; 8],
            contrast_n: 0,
            since_switch: 0,
            norm: 0.0,
            reverify: None,
            last_step: 0,
            m1: 0.0,
            m0: 0.0,
            init_n: 0,
            init_max: 0.0,
            init_min: f32::MAX,
            ring_cycle: [i64::MIN; RING],
            ring_bit: [0; RING],
            cands: [None; 3],
            lock: None,
            wiring: None,
            locks: 0,
            slips: 0,
            bit_errors: 0,
            bits: 0,
        }
    }

    /// Forget everything (input re-routed).
    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// Feed one sample: unwrapped carrier phase (radians), normalised radius and whether the
    /// relative decoder's signal gate is open.
    #[inline]
    pub fn process(&mut self, phase: f64, radius: f32, signal: bool) {
        self.phase = phase;
        if !signal {
            if self.signal {
                self.signal_lost();
            }
            self.signal = false;
            return;
        }
        self.signal = true;
        let q = ((phase + RAMP) / QUARTER).floor() as i64;
        match self.quarter {
            Some(prev) if prev == q => {}
            Some(prev) => {
                let step = (q - prev).signum();
                let turned = self.last_step != 0 && step != self.last_step;
                if self.acc_n > 0 {
                    let n = self.acc_n as f32;
                    let raw = self.acc / n;
                    // Within the steady part of a bit the radius is constant: a quarter whose
                    // radius wanders (filter transient after a turnaround, noise burst) or that
                    // saw a click or dropout gives no bit.
                    let var = (self.acc2 / n - raw * raw).max(0.0);
                    let steady = !self.acc_bad && !turned && var.sqrt() <= QUARTER_CV * raw;
                    self.norm = if self.norm > 0.0 { self.norm + (raw - self.norm) / 16.0 } else { raw };
                    self.finish_quarter(prev, raw / self.norm.max(1e-9), steady);
                }
                if (q - prev).abs() > 64 || turned {
                    // A jump or a turnaround: the cycle count may have slipped.
                    self.distrust();
                }
                self.last_step = step;
                self.start_quarter(q);
            }
            None => self.start_quarter(q),
        }
        // Clicks and dropouts can make the phase tracker gain or lose cycles: distrust the
        // position until enough bits confirm it again.
        if self.norm > 0.0 && !(ANOMALY_LOW * self.norm..=ANOMALY_HIGH * self.norm).contains(&radius) {
            if !self.acc_bad {
                self.distrust();
            }
            self.acc_bad = true;
        }
        let o = ((phase + OCTANT / 2.0) / OCTANT).floor() as i64;
        if self.octant != Some(o) {
            if let Some(prev) = self.octant.filter(|_| self.oacc_n > 0) {
                let mean = self.oacc / self.oacc_n as f32 / self.norm.max(1e-9);
                self.finish_octant(prev, mean);
            }
            self.octant = Some(o);
            self.oacc = 0.0;
            self.oacc_n = 0;
        }
        if radius.is_finite() {
            self.acc += radius;
            self.acc2 += radius * radius;
            self.acc_n += 1;
            self.oacc += radius;
            self.oacc_n += 1;
        }
    }

    fn start_quarter(&mut self, q: i64) {
        self.quarter = Some(q);
        self.acc = 0.0;
        self.acc2 = 0.0;
        self.acc_n = 0;
        self.acc_bad = false;
    }

    fn finish_octant(&mut self, o: i64, mean: f32) {
        if self.init_n < 8 {
            return;
        }
        let half = ((self.m1 - self.m0) * 0.5).max(1e-6);
        let thr = 0.5 * (self.m1 + self.m0);
        let k = ((mean - thr).abs() / half).min(2.0);
        // Faster while learning, slower once settled.
        let a = if self.contrast_n < 64 { 1.0 / 6.0 } else { CONTRAST_A };
        self.contrast_n = self.contrast_n.saturating_add(1);
        if let Some(cv) = self.contrast.get_mut(o.rem_euclid(8) as usize) {
            *cv += a * (k - *cv);
        }
    }

    /// Decoder phase (0..2π) where the level changes from one cycle to the next: the minimum
    /// of the octant contrast, refined by parabolic interpolation.
    pub fn transition_phase(&self) -> f64 {
        let c = &self.contrast;
        let mut m = 0;
        for k in 1..8 {
            if c[k] < c[m] {
                m = k;
            }
        }
        let (a, b, d) = (c[(m + 7) % 8] as f64, c[m] as f64, c[(m + 1) % 8] as f64);
        let den = a - 2.0 * b + d;
        let frac = if den > 1e-9 { (0.5 * (a - d) / den).clamp(-0.5, 0.5) } else { 0.0 };
        ((m as f64 + frac) * OCTANT).rem_euclid(TAU)
    }

    fn signal_lost(&mut self) {
        self.quarter = None;
        self.acc = 0.0;
        self.acc_n = 0;
        self.octant = None;
        self.oacc = 0.0;
        self.oacc_n = 0;
        self.last_step = 0;
        // Keep the lock: if the needle did not move, fresh bits confirm it within a few cycles.
        self.distrust();
    }

    /// Forget the bits seen so far and re-verify the lock (if any) on fresh ones.
    fn distrust(&mut self) {
        self.clear_bits();
        self.cands = [None; 3];
        if self.lock.is_some() {
            self.reverify = Some(0);
        }
    }

    fn clear_bits(&mut self) {
        self.ring_cycle = [i64::MIN; RING];
    }

    fn slot(c: i64) -> usize {
        c.rem_euclid(RING as i64) as usize
    }

    fn finish_quarter(&mut self, q: i64, mean: f32, steady: bool) {
        let bin = q.rem_euclid(4) as usize;
        let c = q.div_euclid(4);
        let ready = self.init_n >= 8;
        if bin == self.sample_bin as usize {
            if !ready {
                self.init_n += 1;
                self.init_max = self.init_max.max(mean);
                self.init_min = self.init_min.min(mean);
                if self.init_n >= 8 {
                    self.m1 = self.init_max;
                    self.m0 = if self.init_min > 0.92 * self.init_max {
                        self.init_max * ZERO_LEVEL
                    } else {
                        self.init_min
                    };
                }
                return;
            }
            if !steady {
                return;
            }
            let thr = 0.5 * (self.m1 + self.m0);
            let bit = u8::from(mean > thr);
            if bit == 1 {
                self.m1 += LEVEL_A * (mean - self.m1);
            } else {
                self.m0 += LEVEL_A * (mean - self.m0);
            }
            // Keep the two levels apart (a long run of equal bits must not merge them).
            if self.m0 > 0.95 * self.m1 {
                self.m0 = self.m1 * ZERO_LEVEL;
            }
            self.on_bit(c, bit);
        }
        if ready && self.lock.is_none() {
            self.adapt_sample_bin();
        }
    }

    /// Sample the quarter opposite the point where the level changes.
    fn adapt_sample_bin(&mut self) {
        self.since_switch = self.since_switch.saturating_add(1);
        if self.since_switch < 12 || self.contrast_n < 48 {
            return;
        }
        let target = self.transition_phase() + PI;
        let dist = |q: u8| {
            let d = (q as f64 * QUARTER - target).rem_euclid(TAU);
            d.min(TAU - d)
        };
        if dist(self.sample_bin) <= SWITCH_ANGLE {
            return;
        }
        let want = (0..4u8).min_by(|a, b| dist(*a).total_cmp(&dist(*b))).unwrap_or(self.sample_bin);
        if want != self.sample_bin {
            self.sample_bin = want;
            self.since_switch = 0;
            self.clear_bits();
            self.cands = [None; 3];
        }
    }

    fn on_bit(&mut self, c: i64, bit: u8) {
        let s = Self::slot(c);
        self.ring_cycle[s] = c;
        self.ring_bit[s] = bit;
        self.bits += 1;
        let idx = self.index;

        if let Some(mut l) = self.lock {
            if let Some(n) = self.reverify {
                self.reverify = Some(n + 1);
                if n + 1 >= REVERIFY_BITS {
                    self.reverify_lock(&mut l);
                }
                return;
            }
            let err = l.expect(idx, c) != Some(bit);
            l.errors = (l.errors << 1) | u32::from(err);
            if err {
                self.bit_errors += 1;
            } else if l.extend(c) {
                l.verified = l.verified.saturating_add(1);
            }
            if l.errors.count_ones() >= UNLOCK_ERRORS {
                self.lock = None;
            } else {
                self.lock = Some(l);
                if (l.errors & 0xff).count_ones() > REPORT_ERRORS {
                    // Errors pile up: probably a slip the anomaly check missed.
                    self.distrust();
                }
                return;
            }
        }

        let mut locked = None;
        for slot in self.cands.iter_mut() {
            let Some(h) = slot.as_mut() else {
                continue;
            };
            if h.expect(idx, c) != Some(bit) {
                *slot = None;
                continue;
            }
            if h.extend(c) {
                h.verified += 1;
            }
            if h.verified >= h.need {
                locked = Some(*h);
            }
        }
        if let Some(h) = locked {
            self.lock = Some(Hyp { errors: 0, ..h });
            self.reverify = None;
            let quadrant = (self.transition_phase() / QUARTER).round() as i64;
            self.wiring = Some(Wiring::from_parts(h.reversed, quadrant.rem_euclid(4) as u8));
            self.locks = self.locks.saturating_add(1);
            self.cands = [None; 3];
            return;
        }
        if self.cands[0].is_none() && self.cands[1].is_none() {
            self.acquire(c);
        }
    }

    /// Check the fresh bits against the lock and its neighbours ±[`MAX_SLIP`] cycles. Exactly
    /// one offset must explain every fresh bit: it becomes the lock. None: the needle moved,
    /// search again. Several: wait for more bits, then give up.
    fn reverify_lock(&mut self, l: &mut Hyp) {
        let idx = self.index;
        // Best and second-best offsets by mismatches among the fresh bits.
        let mut best: Option<(u32, Hyp)> = None;
        let mut second = u32::MAX;
        for d in std::iter::once(0).chain((1..=MAX_SLIP).flat_map(|d| [d, -d])) {
            let mut h = Hyp { off: l.off + d, ..*l };
            let mut miss = 0u32;
            for s in 0..RING {
                let c = self.ring_cycle[s];
                if c != i64::MIN && h.expect(idx, c) != Some(self.ring_bit[s]) {
                    miss += 1;
                }
            }
            match best {
                Some((b, _)) if miss >= b => second = second.min(miss),
                _ => {
                    if let Some((b, _)) = best {
                        second = second.min(b);
                    }
                    best = Some((miss, h));
                }
            }
        }
        let fresh = self.reverify.unwrap_or(0);
        // One bad bit is tolerated (the turnaround itself); the runner-up must be clearly worse.
        let found = best.filter(|(m, _)| *m <= 1).map(|(_, h)| h);
        let ambiguous = second <= best.map(|(m, _)| m).unwrap_or(0) + 4;
        match found {
            Some(h) if !ambiguous => {
                if h.off != l.off {
                    self.slips = self.slips.saturating_add(1);
                }
                *l = Hyp { errors: 0, span: None, ..h };
                self.lock = Some(*l);
                self.reverify = None;
            }
            Some(_) if fresh < REVERIFY_GIVE_UP => {}
            _ => {
                self.lock = None;
                self.reverify = None;
            }
        }
    }

    fn window(&self, lo: i64) -> Option<(u32, u32)> {
        let mut fwd = 0u32;
        let mut rev = 0u32;
        for i in 0..DEGREE as i64 {
            let c = lo + i;
            let s = Self::slot(c);
            if self.ring_cycle[s] != c {
                return None;
            }
            let b = u32::from(self.ring_bit[s]);
            fwd |= b << i;
            rev |= b << (DEGREE as i64 - 1 - i);
        }
        Some((fwd, rev))
    }

    /// Look the latest 24 bits up in both directions.
    fn acquire(&mut self, c: i64) {
        let last = DEGREE as i64 - 1;
        let Some((lo, (fwd, rev))) =
            [c - last, c].into_iter().find_map(|lo| self.window(lo).map(|w| (lo, w)))
        else {
            return;
        };
        let idx = self.index;
        let span = Some((lo, lo + last));
        if let Some(s) = idx.lookup(fwd) {
            let off = s as i64 - lo;
            self.cands[0] = Some(Hyp {
                reversed: false,
                off,
                cursor: Cursor { index: s as i64, state: fwd },
                span,
                verified: 0,
                need: LOCK_BITS,
                errors: 0,
            });
        }
        if let Some(s) = idx.lookup(rev) {
            // Decoder cycle lo + i is record cycle s + 23 − i.
            let off = s as i64 + last + lo;
            self.cands[1] = Some(Hyp {
                reversed: true,
                off,
                cursor: Cursor { index: s as i64, state: rev },
                span,
                verified: 0,
                need: LOCK_BITS,
                errors: 0,
            });
        }
    }

    /// Decoder phase at which the record cycle sampled in decoder cycle 0 starts: the level
    /// change before the sampling quarter's centre.
    fn theta(&self) -> f64 {
        let t = self.transition_phase();
        if t > self.sample_bin as f64 * QUARTER {
            t - TAU
        } else {
            t
        }
    }

    /// Position status.
    pub fn status(&self) -> PositionStatus {
        if !self.signal {
            PositionStatus::NoSignal
        } else if self.record_cycles().is_some() {
            PositionStatus::Locked
        } else {
            PositionStatus::Searching
        }
    }

    /// Record position in carrier cycles, only while locked and the carrier is present.
    pub fn record_cycles(&self) -> Option<f64> {
        let l = self.lock.as_ref().filter(|_| self.signal)?;
        if (l.errors & 0xff).count_ones() > REPORT_ERRORS || self.reverify.is_some() {
            return None;
        }
        let turns = (self.phase - self.theta()) / TAU;
        Some(if l.reversed { l.off as f64 + 1.0 - turns } else { l.off as f64 + turns })
    }

    /// Confidence 0..1 of the reported position: rises from ≈ 0.4 at lock to 1 after 64
    /// confirmed bits, lowered by recent bit errors; 0 without a lock.
    pub fn confidence(&self) -> f32 {
        match self.lock.as_ref().filter(|_| self.signal) {
            Some(l) => {
                let v = l.verified.min(FULL_CONFIDENCE_BITS) as f32 / FULL_CONFIDENCE_BITS as f32;
                let e = l.errors.count_ones() as f32 / UNLOCK_ERRORS as f32;
                (v * (1.0 - e)).clamp(0.0, 1.0)
            }
            None => 0.0,
        }
    }

    /// Wiring found by the latest lock (kept while searching again).
    pub fn wiring(&self) -> Option<Wiring> {
        self.wiring
    }

    /// Locks acquired since creation.
    pub fn locks(&self) -> u32 {
        self.locks
    }

    /// Cycle slips repaired without losing the lock.
    pub fn slips(&self) -> u32 {
        self.slips
    }

    /// Bits decided and bit errors seen while locked (diagnostics).
    pub fn bit_counts(&self) -> (u64, u64) {
        (self.bits, self.bit_errors)
    }
}

/// Generates the DjCraft timecode signal following any speed curve.
#[derive(Debug, Clone)]
pub struct CodeGenerator {
    sr: f64,
    nominal_hz: f64,
    /// Carrier phase in radians (2π × record cycles).
    phase: f64,
    cursor: Cursor,
    index: &'static PositionIndex,
    /// Peak amplitude of a `1` bit.
    pub amplitude: f32,
}

impl CodeGenerator {
    /// Generator at the nominal 2 kHz carrier.
    pub fn new(sample_rate: u32) -> Self {
        Self::with_nominal(CARRIER_HZ, sample_rate)
    }

    /// Generator whose speed 1.0 gives `nominal_hz` (e.g. a 33⅓ record at 45 rpm).
    pub fn with_nominal(nominal_hz: f64, sample_rate: u32) -> Self {
        let index = PositionIndex::global();
        Self {
            sr: sample_rate.max(1) as f64,
            nominal_hz,
            phase: 0.0,
            cursor: Cursor::at(index, 0),
            index,
            amplitude: PEAK,
        }
    }

    /// Move to a record time (seconds at nominal speed).
    pub fn seek_secs(&mut self, secs: f64) {
        self.phase = secs * CARRIER_HZ * TAU;
    }

    /// Current record time (seconds at nominal speed).
    pub fn record_secs(&self) -> f64 {
        self.phase / (TAU * CARRIER_HZ)
    }

    fn level(&mut self, k: i64) -> f32 {
        if k < 0 {
            return 1.0;
        }
        match self.cursor.bit(self.index, k) {
            Some(0) => ZERO_LEVEL,
            _ => 1.0,
        }
    }

    /// Amplitude envelope (1 or [`ZERO_LEVEL`], with ramps) at carrier phase `phi`.
    pub fn envelope(&mut self, phi: f64) -> f32 {
        let k = (phi / TAU).floor();
        let psi = phi - k * TAU;
        let k = k as i64;
        let (a, b, w) = if psi < RAMP {
            (self.level(k - 1), self.level(k), (psi + RAMP) / (2.0 * RAMP))
        } else if psi > TAU - RAMP {
            (self.level(k), self.level(k + 1), (psi - (TAU - RAMP)) / (2.0 * RAMP))
        } else {
            return self.level(k);
        };
        a + (b - a) * (0.5 * (1.0 - (PI * w).cos())) as f32
    }

    /// Next stereo sample at `speed` (signed ratio of nominal).
    #[inline]
    pub fn next(&mut self, speed: f64) -> (f32, f32) {
        let a = self.amplitude * self.envelope(self.phase);
        let out = ((self.phase.cos() as f32) * a, (self.phase.sin() as f32) * a);
        self.phase += TAU * self.nominal_hz * speed / self.sr;
        out
    }

    /// Fill an interleaved stereo buffer at constant speed.
    pub fn render(&mut self, speed: f64, out: &mut [f32]) {
        for f in out.as_chunks_mut::<2>().0 {
            let (l, r) = self.next(speed);
            f[0] = l;
            f[1] = r;
        }
    }

    /// Generate `seconds` of interleaved stereo following `speed_at(t)`. Allocates.
    pub fn generate(&mut self, seconds: f64, speed_at: impl Fn(f64) -> f64) -> Vec<f32> {
        let frames = (seconds * self.sr).max(0.0) as usize;
        let mut out = Vec::with_capacity(frames * 2);
        for i in 0..frames {
            let (l, r) = self.next(speed_at(i as f64 / self.sr));
            out.push(l);
            out.push(r);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sequence_has_maximal_period_and_index_finds_every_window() {
        // The register returns to its initial state after exactly 2^24 − 1 steps and not before:
        // the polynomial is primitive, so every non-zero 24-bit window occurs exactly once.
        let mut s = INITIAL_STATE;
        let mut n = 0u32;
        loop {
            s = step_forward(s);
            n += 1;
            if s == INITIAL_STATE || n > PERIOD {
                break;
            }
        }
        assert_eq!(n, PERIOD);
        let idx = PositionIndex::global();
        for i in [0u32, 1, 255, 256, 257, 1_000_003, PERIOD - 1, PERIOD - 256, 12_345_678] {
            let st = idx.state_at(i);
            assert_eq!(idx.lookup(st), Some(i));
            assert_eq!(step_back(step_forward(st)), st);
        }
        assert_eq!(idx.lookup(0), None);
    }

    #[test]
    fn cursor_reads_both_ways_and_jumps() {
        let idx = PositionIndex::global();
        let mut reference = Vec::new();
        let mut s = idx.state_at(5000);
        for _ in 0..2000 {
            reference.push((s & 1) as u8);
            s = step_forward(s);
        }
        let mut c = Cursor::at(idx, 5000);
        for k in (0..2000).rev().step_by(7) {
            assert_eq!(c.bit(idx, 5000 + k as i64), Some(reference[k]));
        }
        for k in (0..2000).step_by(3) {
            assert_eq!(c.bit(idx, 5000 + k as i64), Some(reference[k]));
        }
        assert_eq!(c.bit(idx, -1), None);
        assert_eq!(c.bit(idx, PERIOD as i64), None);
    }

    #[test]
    fn generator_envelope_is_continuous_and_carries_the_bits() {
        let mut g = CodeGenerator::new(48_000);
        let idx = PositionIndex::global();
        let mut prev = g.envelope(0.0);
        let steps = 20_000;
        for i in 1..steps {
            let phi = i as f64 * TAU * 300.0 / steps as f64;
            let e = g.envelope(phi);
            // Raised-cosine ramp: slope at most (1 − 0.75) · π/2 / (π/2) = 0.25 per radian.
            assert!(((e - prev).abs() as f64) <= 0.26 * TAU * 300.0 / steps as f64, "step at {phi}");
            prev = e;
        }
        let mut c = Cursor::at(idx, 0);
        for k in 0..300i64 {
            let mid = g.envelope(k as f64 * TAU + PI);
            let want = if c.bit(idx, k) == Some(1) { 1.0 } else { ZERO_LEVEL };
            assert_eq!(mid, want);
        }
    }

    // ---------------------------------------------------------------- end to end

    use crate::timecode::{TimecodeConfig, TimecodeDecoder, TimecodeFormat};

    fn djcraft() -> TimecodeConfig {
        TimecodeConfig { format: TimecodeFormat::DjCraft, ..Default::default() }
    }

    /// Generated signal with the true record time of every frame.
    struct Signal {
        sr: u32,
        buf: Vec<f32>,
        truth: Vec<f64>,
    }

    fn make(sr: u32, start_secs: f64, secs: f64, speed_at: impl Fn(f64) -> f64) -> Signal {
        let mut g = CodeGenerator::new(sr);
        g.seek_secs(start_secs);
        let frames = (secs * sr as f64) as usize;
        let mut buf = Vec::with_capacity(frames * 2);
        let mut truth = Vec::with_capacity(frames);
        for i in 0..frames {
            truth.push(g.record_secs());
            let (l, r) = g.next(speed_at(i as f64 / sr as f64));
            buf.push(l);
            buf.push(r);
        }
        Signal { sr, buf, truth }
    }

    /// Deterministic noise in [-0.5, 0.5).
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> f32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 40) as f32 / (1u64 << 24) as f32 - 0.5
        }
        fn gauss(&mut self) -> f32 {
            (0..6).map(|_| self.next()).sum::<f32>() * std::f32::consts::SQRT_2
        }
    }

    #[derive(Debug)]
    struct Outcome {
        /// Seconds from the start until the first reported position.
        lock_at: Option<f64>,
        /// Worst error of any reported position (seconds of record time).
        max_err: f64,
        /// Share of frames after the first lock that carry a position.
        coverage: f64,
        wiring: Option<Wiring>,
        /// Mean direction-corrected speed over the last 100 ms.
        tail_speed: f64,
    }

    fn decode(sig: &Signal, cfg: TimecodeConfig) -> Outcome {
        let mut d = TimecodeDecoder::new(sig.sr, cfg);
        let mut lock_at = None;
        let mut max_err: f64 = 0.0;
        let mut reported = 0usize;
        let mut lock_frame = 0usize;
        let frames = sig.truth.len();
        let tail = frames.saturating_sub(sig.sr as usize / 10);
        let mut tail_speed = 0.0;
        for (i, f) in sig.buf.as_chunks::<2>().0.iter().enumerate() {
            d.process_sample(f[0], f[1]);
            if let Some(p) = d.position_secs() {
                if lock_at.is_none() {
                    lock_at = Some(i as f64 / sig.sr as f64);
                    lock_frame = i;
                }
                reported += 1;
                max_err = max_err.max((p - sig.truth[i]).abs());
            }
            if i >= tail {
                tail_speed += d.corrected_speed() / (frames - tail) as f64;
            }
        }
        let after = frames.saturating_sub(lock_frame).max(1);
        Outcome {
            lock_at,
            max_err,
            coverage: reported as f64 / after as f64,
            wiring: d.position_decoder().wiring(),
            tail_speed,
        }
    }

    /// Lock within `lock` seconds, every reported position within 1 ms of the truth.
    fn assert_tracks(what: &str, o: &Outcome, lock: f64, coverage: f64) {
        let at = o.lock_at.unwrap_or_else(|| panic!("{what}: never locked ({o:?})"));
        assert!(at < lock, "{what}: locked after {at:.3} s");
        assert!(o.max_err < 0.001, "{what}: position error {:.4} s", o.max_err);
        assert!(o.coverage > coverage, "{what}: position reported for {:.2} of the time", o.coverage);
    }

    #[test]
    fn needle_drop_locks_fast_at_every_rate_in_both_directions() {
        for sr in [44_100, 48_000, 88_200, 96_000] {
            for (speed, start) in [(1.0, 312.25), (-1.0, 1500.5), (0.5, 7.0), (2.5, 4000.0), (-3.0, 60.0)] {
                let sig = make(sr, start, 0.6, |_| speed);
                let o = decode(&sig, djcraft());
                assert_tracks(&format!("{sr} Hz speed {speed}"), &o, 0.03 + 0.05 / f64::abs(speed), 0.97);
                assert_eq!(o.wiring, Some(Wiring::Normal));
            }
        }
    }

    #[test]
    fn speed_sweeps_stops_and_scratches_keep_the_position() {
        let sr = 48_000;
        // Sweep from +3× through a stop to −3× and back.
        let sweep = |t: f64| 3.0 * (std::f64::consts::TAU * 0.25 * t).cos();
        let o = decode(&make(sr, 100.0, 4.0, sweep), djcraft());
        assert_tracks("sweep", &o, 0.05, 0.8);
        // Baby scratches: ±1.5× at 3 Hz around a point.
        let scratch = |t: f64| 1.5 * (std::f64::consts::TAU * 3.0 * t).sin();
        let o = decode(&make(sr, 200.0, 2.0, scratch), djcraft());
        assert_tracks("scratch", &o, 0.1, 0.7);
        // Hold still for half a second, then start: the position survives the stop.
        let start_stop = |t: f64| if (0.5..1.0).contains(&t) { 0.0 } else { 1.0 };
        let o = decode(&make(sr, 50.0, 1.6, start_stop), djcraft());
        assert_tracks("stop and go", &o, 0.05, 0.6);
    }

    #[test]
    fn noise_hum_clicks_dropouts_and_level_changes() {
        let sr = 48_000;
        let mut sig = make(sr, 900.0, 3.0, |_| 1.0);
        let mut rng = Rng(0x5eed_1234_abcd_0001);
        let carrier_rms = PEAK * 0.875 / std::f32::consts::SQRT_2;
        for (i, f) in sig.buf.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            let t = i as f32 / sr as f32;
            // ±6 dB level swell (warped record, cartridge), 20 dB SNR noise, 50 Hz hum.
            let swell = 10f32.powf(0.3 * (std::f32::consts::TAU * 0.7 * t).sin());
            let hum = 0.02 * (std::f32::consts::TAU * 50.0 * t).sin();
            f[0] = f[0] * swell + rng.gauss() * carrier_rms * 0.1 + hum;
            f[1] = f[1] * swell + rng.gauss() * carrier_rms * 0.1 + hum;
            // A click every 250 ms, a 4 ms dropout every 700 ms.
            if i % (sr as usize / 4) < 2 {
                f[0] += 0.9;
                f[1] -= 0.9;
            }
            if i % (sr as usize * 7 / 10) < sr as usize / 250 {
                f[0] = 0.0;
                f[1] = 0.0;
            }
        }
        let o = decode(&sig, djcraft());
        assert_tracks("noisy", &o, 0.1, 0.75);
    }

    /// RIAA playback curve (IEC 60098 time constants 3180 µs, 318 µs, 75 µs), bilinear transform.
    fn riaa_deemphasis(buf: &mut [f32], sr: u32) {
        let (t1, t2, t3) = (3180e-6, 318e-6, 75e-6);
        let k = 2.0 * sr as f64;
        // H(s) = (1 + s t2) / ((1 + s t1)(1 + s t3)) with s = k(1 − z⁻¹)/(1 + z⁻¹): the numerator
        // becomes ((1 + k t2) + (1 − k t2) z⁻¹)(1 + z⁻¹). Normalised to unity gain at 1 kHz.
        let n0 = 1.0 + k * t2;
        let n1 = 1.0 - k * t2;
        let num = [n0, n0 + n1, n1];
        let d1 = [1.0 + k * t1, 1.0 - k * t1];
        let d3 = [1.0 + k * t3, 1.0 - k * t3];
        let den = [d1[0] * d3[0], d1[0] * d3[1] + d1[1] * d3[0], d1[1] * d3[1]];
        // Gain at 1 kHz.
        let w = std::f64::consts::TAU * 1000.0 / sr as f64;
        let z = |c: [f64; 3]| {
            let re = c[0] + c[1] * w.cos() + c[2] * (2.0 * w).cos();
            let im = -c[1] * w.sin() - c[2] * (2.0 * w).sin();
            (re * re + im * im).sqrt()
        };
        let g = z(den) / z(num);
        for ch in 0..2 {
            let (mut x1, mut x2, mut y1, mut y2) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
            for f in buf.as_chunks_mut::<2>().0 {
                let x = f[ch] as f64;
                let y = (num[0] * x + num[1] * x1 + num[2] * x2 - den[1] * y1 - den[2] * y2) / den[0];
                x2 = x1;
                x1 = x;
                y2 = y1;
                y1 = y;
                f[ch] = (y * g) as f32;
            }
        }
    }

    #[test]
    fn phono_colouration_is_tolerated() {
        // A flat signal (CD) into a phono input: the RIAA playback curve tilts and phase-shifts it.
        for sr in [44_100, 96_000] {
            let mut sig = make(sr, 333.0, 1.5, |t| 1.0 + 0.3 * (std::f64::consts::TAU * t).sin());
            riaa_deemphasis(&mut sig.buf, sr);
            let o = decode(&sig, djcraft());
            assert_tracks(&format!("RIAA {sr}"), &o, 0.1, 0.9);
        }
    }

    #[test]
    fn wiring_is_detected_and_direction_corrected() {
        let sr = 48_000;
        type Fix = fn(f32, f32) -> (f32, f32);
        let cases: [(Fix, Wiring); 6] = [
            (|l, r| (l, r), Wiring::Normal),
            (|l, r| (-l, -r), Wiring::BothInverted),
            (|l, r| (l, -r), Wiring::RightInverted),
            (|l, r| (-l, r), Wiring::LeftInverted),
            (|l, r| (r, l), Wiring::Swapped),
            (|l, r| (-r, -l), Wiring::SwappedBothInverted),
        ];
        for (fix, want) in cases {
            let mut sig = make(sr, 640.0, 0.5, |_| 1.0);
            for f in sig.buf.as_chunks_mut::<2>().0 {
                let (l, r) = fix(f[0], f[1]);
                f[0] = l;
                f[1] = r;
            }
            let o = decode(&sig, djcraft());
            assert_tracks(&format!("{want:?}"), &o, 0.06, 0.95);
            assert_eq!(o.wiring, Some(want));
            assert!((o.tail_speed - 1.0).abs() < 0.01, "{want:?}: speed {}", o.tail_speed);
        }
    }

    #[test]
    fn no_position_without_the_code() {
        let sr = 48_000;
        // A plain carrier at the same frequency (no code): speed yes, position never.
        let mut plain = crate::timecode::TimecodeGenerator::new(CARRIER_HZ, sr);
        let buf = plain.generate(2.0, |t| 1.0 + 0.5 * (std::f64::consts::TAU * t).sin());
        let sig = Signal { sr, truth: vec![0.0; buf.len() / 2], buf };
        let o = decode(&sig, djcraft());
        assert_eq!(o.lock_at, None);
        assert!((o.tail_speed - 1.0).abs() < 0.6);
        // Noise.
        let mut rng = Rng(77);
        let buf: Vec<f32> = (0..sr * 4).map(|_| rng.gauss() * 0.2).collect();
        let sig = Signal { sr, truth: vec![0.0; buf.len() / 2], buf };
        assert_eq!(decode(&sig, djcraft()).lock_at, None);
        // The DjCraft signal decoded as a format without a code: relative only.
        let sig = make(sr, 10.0, 0.5, |_| 1.0);
        let mut d = TimecodeDecoder::new(sr, TimecodeConfig::default());
        d.process(&sig.buf);
        assert!(d.signal());
        assert_eq!(d.position_status(), PositionStatus::Unsupported);
        assert_eq!(d.position_secs(), None);
    }
}
