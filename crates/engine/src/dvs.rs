//! DVS (digital vinyl system): sound-card input → timecode decoding → deck control.
//!
//! ```text
//!  input callback (cpal)            audio callback (Engine::process)
//!  ─────────────────────            ─────────────────────────────────
//!  InputFeeder ──4-ch frames──▶ rtrb ──▶ Dvs::begin_block
//!  (device rate, own clock)               ├─ drift-compensating resampler → engine rate
//!                                         ├─ inputs 1/2, 3/4 → per-deck TimecodeDecoder
//!                                         ├─ Relative: deck.set_external_rate(speed)
//!                                         ├─ Absolute: speed + needle position → deck
//!                                         └─ Through:  deck.process_through(input)
//! ```
//!
//! # Input resampling
//!
//! The ring always carries four channels per frame (inputs 1–4; missing device channels are
//! zero) at the **input device's** rate, which may differ from the engine rate and drift
//! against it when input and output are separate devices. The consumer converts with a
//! [`djcraft_dsp::drift::AdaptiveResampler`] whose ratio a
//! [`djcraft_dsp::drift::DriftController`] trims so that the buffered input stays at a target
//! level: one input block + one output block + [`SAFETY_SECS`]. The buffered amount is
//! measured as a "virtual fill": the ring level plus the frames the device has captured since
//! its last callback (extrapolated from the callback's timestamp), which removes the sawtooth
//! of block-wise delivery from the measurement.
//!
//! Defined behaviour, never blocking or allocating on either thread:
//! * **Start / underrun**: until the ring holds the target, the input is silent. When the
//!   ring runs dry the input fades out over [`FADE_SECS`] from the last value, counts one
//!   underrun and waits to refill to the target, then fades back in.
//! * **Overrun**: more than [`OVERRUN_SECS`] above the target (input clock far faster, or the
//!   output stalled): fade out, drop the excess back to the target, fade in; counts one
//!   overrun. A full ring makes the input callback drop its block (counted separately).
//! * The master output never sees a step: only the input's own contribution (through mode)
//!   fades, and the timecode decoders read the faded input as a short loss of signal.
//!
//! The ring exists for the whole engine lifetime; the producer end is parked in
//! [`DvsInputPort`] and lent to an input stream as an [`InputFeeder`], which returns it when
//! dropped. Without an input stream the decks simply see "no signal".
//!
//! # Absolute mode
//!
//! With the DjCraft timecode signal ([`djcraft_dsp::timecode_position`]) a deck in
//! [`DvsMode::Absolute`] follows the needle: the decoded record position minus the lead-in is
//! the track position. A needle drop moves the playhead (jump when more than
//! [`JUMP_SECS`] off, otherwise a gentle rate correction); in the lead-in the deck waits at the
//! start, past the end of the track it waits at the end. Without a confirmed position the deck
//! behaves exactly as in relative mode (never a guessed position). A user jump (hot cue, beat
//! jump, seek, loop) cannot be matched by the record, so it switches the deck to relative mode.

use crate::deck::Deck;
use crate::state::{AtomicF32, AtomicF64, SharedState};
use djcraft_dsp::drift::{AdaptiveResampler, DriftController};
use djcraft_dsp::timecode::{TimecodeConfig, TimecodeDecoder};
use djcraft_dsp::timecode_position::{PositionStatus, Wiring, LEAD_IN_SECS};
use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::Arc;
use std::time::Instant;

/// Channels per frame in the input ring (inputs 1–4).
pub const INPUT_CHANNELS: usize = 4;
/// Stereo input pairs (1/2 and 3/4).
pub const INPUT_PAIRS: usize = INPUT_CHANNELS / 2;
/// Ring capacity in frames (≈ 340 ms at 96 kHz).
pub const INPUT_RING_FRAMES: usize = 32_768;
/// Points kept per deck for the X/Y signal scope.
pub const SCOPE_POINTS: usize = 128;
/// Length of the platter-stop ramp after the timecode signal disappears.
pub const SIGNAL_LOSS_RAMP_SECS: f64 = 0.15;
/// Input fade on start, underrun and overrun.
pub const FADE_SECS: f64 = 0.002;
/// Extra buffering beyond one input and one output block (absorbs callback jitter).
pub const SAFETY_SECS: f64 = 0.005;
/// Buffered input above the target that counts as an overrun.
pub const OVERRUN_SECS: f64 = 0.05;
/// Drift loop natural frequency and correction limit (±2 %).
const DRIFT_BANDWIDTH_HZ: f64 = 0.2;
const DRIFT_LIMIT: f64 = 0.02;
/// Absolute mode: farther than this from the needle position, the deck jumps.
pub const JUMP_SECS: f64 = 0.03;
/// Absolute mode: a deck position this far from where it should be was moved by the user.
const USER_JUMP_SECS: f64 = 0.1;
/// Absolute mode: time constant of the gentle position correction, and its limit.
const CORRECT_TAU_SECS: f64 = 0.5;
const CORRECT_LIMIT: f64 = 0.02;

/// How a deck uses its timecode input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DvsMode {
    /// Internal transport; the input is ignored (still metered).
    #[default]
    Off,
    /// The control record drives speed and direction.
    Relative,
    /// The input audio replaces the track (play real records through the mixer).
    Through,
    /// The control record drives speed, direction and the track position (DjCraft timecode
    /// signal only; falls back to relative while the position is not known).
    Absolute,
}

impl DvsMode {
    /// All modes, in cycle order.
    pub const ALL: [DvsMode; 4] = [DvsMode::Off, DvsMode::Absolute, DvsMode::Relative, DvsMode::Through];

    /// Next mode in the Off → Absolute → Relative → Through cycle; Absolute is skipped when
    /// the timecode has no position code.
    pub fn next(self, absolute_available: bool) -> DvsMode {
        match self {
            DvsMode::Off if absolute_available => DvsMode::Absolute,
            DvsMode::Off | DvsMode::Absolute => DvsMode::Relative,
            DvsMode::Relative => DvsMode::Through,
            DvsMode::Through => DvsMode::Off,
        }
    }

    /// Short label for buttons.
    pub fn short_label(self) -> &'static str {
        match self {
            DvsMode::Off => "INT",
            DvsMode::Relative => "REL",
            DvsMode::Through => "THRU",
            DvsMode::Absolute => "ABS",
        }
    }

    /// Longer name.
    pub fn label(self) -> &'static str {
        match self {
            DvsMode::Off => "Internal",
            DvsMode::Relative => "Relative",
            DvsMode::Through => "Through",
            DvsMode::Absolute => "Absolute",
        }
    }

    /// Stable identifier (settings, automation).
    pub fn id(self) -> &'static str {
        match self {
            DvsMode::Off => "internal",
            DvsMode::Relative => "relative",
            DvsMode::Through => "through",
            DvsMode::Absolute => "absolute",
        }
    }

    /// Parse [`DvsMode::id`] (also accepts "off" and "int").
    pub fn from_id(s: &str) -> Option<DvsMode> {
        match s {
            "off" | "int" => Some(DvsMode::Off),
            _ => DvsMode::ALL.into_iter().find(|m| m.id() == s),
        }
    }

    fn to_u8(self) -> u8 {
        match self {
            DvsMode::Off => 0,
            DvsMode::Relative => 1,
            DvsMode::Through => 2,
            DvsMode::Absolute => 3,
        }
    }

    fn from_u8(v: u8) -> DvsMode {
        match v {
            1 => DvsMode::Relative,
            2 => DvsMode::Through,
            3 => DvsMode::Absolute,
            _ => DvsMode::Off,
        }
    }
}

/// Per-deck DVS settings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DvsDeckConfig {
    /// Timecode decoder settings.
    pub timecode: TimecodeConfig,
    /// Input pair feeding this deck: 0 = inputs 1/2, 1 = inputs 3/4, `None` = none.
    pub input_pair: Option<u8>,
    /// Tempo slider and bend multiply the timecode speed ("software pitch").
    /// Off by default: the record has full control. Not applied in absolute mode.
    pub software_pitch: bool,
}

impl DvsDeckConfig {
    /// Default routing: deck A ← inputs 1/2, deck B ← inputs 3/4, others none.
    pub fn for_deck(deck: usize) -> Self {
        Self {
            timecode: TimecodeConfig::default(),
            input_pair: if deck < INPUT_PAIRS { Some(deck as u8) } else { None },
            software_pitch: false,
        }
    }
}

fn status_to_u8(s: PositionStatus) -> u8 {
    match s {
        PositionStatus::Unsupported => 0,
        PositionStatus::NoSignal => 1,
        PositionStatus::Searching => 2,
        PositionStatus::Locked => 3,
    }
}

const WIRINGS: [Wiring; 7] = [
    Wiring::Normal,
    Wiring::BothInverted,
    Wiring::QuarterTurn,
    Wiring::RightInverted,
    Wiring::LeftInverted,
    Wiring::Swapped,
    Wiring::SwappedBothInverted,
];

/// DVS state of one deck, for the UI.
#[derive(Debug)]
pub struct DvsDeckShared {
    mode: AtomicU8,
    /// Valid timecode carrier present.
    pub signal: AtomicBool,
    /// Decoded speed ratio (signed, 0 without signal).
    pub speed: AtomicF32,
    /// Input level in dBFS.
    pub level_db: AtomicF32,
    /// Rotation quality 0..1.
    pub quality: AtomicF32,
    /// Recent normalised X/Y points (left, right) for the scope.
    pub scope: Vec<(AtomicF32, AtomicF32)>,
    position_status: AtomicU8,
    /// Record position in seconds (record time, lead-in included); NaN when unknown.
    pub record_secs: AtomicF64,
    /// Confidence 0..1 of the record position.
    pub confidence: AtomicF32,
    wiring: AtomicU8,
    /// Absolute mode is following the needle right now (otherwise relative fallback).
    pub following: AtomicBool,
    /// Times the deck left absolute mode because the user moved the playhead.
    pub user_jumps: AtomicU32,
    /// Position locks acquired (needle drops recognised).
    pub locks: AtomicU32,
}

impl DvsDeckShared {
    fn new() -> Self {
        Self {
            mode: AtomicU8::new(0),
            signal: AtomicBool::new(false),
            speed: AtomicF32::default(),
            level_db: AtomicF32::new(-120.0),
            quality: AtomicF32::default(),
            scope: (0..SCOPE_POINTS).map(|_| (AtomicF32::default(), AtomicF32::default())).collect(),
            position_status: AtomicU8::new(0),
            record_secs: AtomicF64::new(f64::NAN),
            confidence: AtomicF32::default(),
            wiring: AtomicU8::new(0),
            following: AtomicBool::new(false),
            user_jumps: AtomicU32::new(0),
            locks: AtomicU32::new(0),
        }
    }

    /// Current mode.
    pub fn mode(&self) -> DvsMode {
        DvsMode::from_u8(self.mode.load(Ordering::Relaxed))
    }

    /// Absolute-position decoding state.
    pub fn position_status(&self) -> PositionStatus {
        match self.position_status.load(Ordering::Relaxed) {
            1 => PositionStatus::NoSignal,
            2 => PositionStatus::Searching,
            3 => PositionStatus::Locked,
            _ => PositionStatus::Unsupported,
        }
    }

    /// Record position (seconds, lead-in included) while locked.
    pub fn record_position(&self) -> Option<f64> {
        let v = self.record_secs.get();
        v.is_finite().then_some(v)
    }

    /// Wiring found from the position code, if any.
    pub fn wiring(&self) -> Option<Wiring> {
        match self.wiring.load(Ordering::Relaxed) {
            0 => None,
            v => WIRINGS.get(v as usize - 1).copied(),
        }
    }
}

/// DVS / audio-input state shared with the UI.
#[derive(Debug)]
pub struct DvsShared {
    /// Per-deck state.
    pub decks: Vec<DvsDeckShared>,
    /// Input samples are arriving and being converted.
    pub input_active: AtomicBool,
    /// Underruns plus overruns (consumer side).
    pub input_xruns: AtomicU64,
    /// Times the input ran dry (faded out, then refilled).
    pub input_underruns: AtomicU64,
    /// Times the input ran far ahead (faded out, excess dropped).
    pub input_overruns: AtomicU64,
    /// Blocks dropped by the input callback because the ring was full.
    pub input_overflows: AtomicU64,
    /// Current ring fill level in input frames.
    pub input_fill: AtomicU32,
    /// Frames per input callback (written by the input stream).
    pub input_block: AtomicU32,
    /// Input device sample rate (0 = same as the engine).
    pub input_rate: AtomicU32,
    /// Buffered input in milliseconds (the input's latency).
    pub input_latency_ms: AtomicF32,
    /// Target buffered input in milliseconds.
    pub input_target_ms: AtomicF32,
    /// Drift correction applied to the resampling ratio (relative; +0.001 = +1000 ppm).
    pub input_correction: AtomicF32,
    // Producer timing (seqlock: odd while being written).
    prod_seq: AtomicU64,
    prod_time_ns: AtomicU64,
    epoch: Instant,
    clock_override: AtomicU64,
}

impl DvsShared {
    /// State for `decks` decks.
    pub fn new(decks: usize) -> Self {
        Self {
            decks: (0..decks).map(|_| DvsDeckShared::new()).collect(),
            input_active: AtomicBool::new(false),
            input_xruns: AtomicU64::new(0),
            input_underruns: AtomicU64::new(0),
            input_overruns: AtomicU64::new(0),
            input_overflows: AtomicU64::new(0),
            input_fill: AtomicU32::new(0),
            input_block: AtomicU32::new(0),
            input_rate: AtomicU32::new(0),
            input_latency_ms: AtomicF32::default(),
            input_target_ms: AtomicF32::default(),
            input_correction: AtomicF32::default(),
            prod_seq: AtomicU64::new(0),
            prod_time_ns: AtomicU64::new(0),
            epoch: Instant::now(),
            clock_override: AtomicU64::new(u64::MAX),
        }
    }

    /// All input xruns (both sides).
    pub fn total_xruns(&self) -> u64 {
        self.input_xruns.load(Ordering::Relaxed) + self.input_overflows.load(Ordering::Relaxed)
    }

    /// Nanoseconds on the clock both callbacks use for timing.
    pub fn now_ns(&self) -> u64 {
        match self.clock_override.load(Ordering::Relaxed) {
            u64::MAX => self.epoch.elapsed().as_nanos().min(u64::MAX as u128 - 1) as u64,
            t => t,
        }
    }

    /// Drive the timing clock by hand (simulations and tests); `None` returns to real time.
    pub fn set_clock(&self, ns: Option<u64>) {
        self.clock_override.store(ns.map(|t| t.min(u64::MAX - 1)).unwrap_or(u64::MAX), Ordering::Relaxed);
    }

    fn note_write(&self, t: u64) {
        let s = self.prod_seq.load(Ordering::Relaxed);
        self.prod_seq.store(s.wrapping_add(1), Ordering::Release);
        self.prod_time_ns.store(t, Ordering::Release);
        self.prod_seq.store(s.wrapping_add(2), Ordering::Release);
    }

    /// Time of the last producer write (`None` before the first one, or while being written
    /// three times in a row).
    fn last_write(&self) -> Option<u64> {
        for _ in 0..3 {
            let a = self.prod_seq.load(Ordering::Acquire);
            let t = self.prod_time_ns.load(Ordering::Acquire);
            let b = self.prod_seq.load(Ordering::Acquire);
            if a == 0 {
                return None;
            }
            if a == b && a.is_multiple_of(2) {
                return Some(t);
            }
        }
        None
    }
}

type Slot = Arc<Mutex<Option<rtrb::Producer<f32>>>>;

/// UI-side owner of the input ring's producer end.
pub struct DvsInputPort {
    slot: Slot,
    shared: Arc<SharedState>,
}

impl DvsInputPort {
    /// Borrow the producer for an input stream. `None` while another feeder
    /// holds it (drop that stream first).
    pub fn take_feeder(&self) -> Option<InputFeeder> {
        let tx = self.slot.lock().take()?;
        Some(InputFeeder { tx: Some(tx), home: self.slot.clone(), shared: self.shared.clone() })
    }
}

/// Producer end of the input ring, owned by an input stream callback.
/// Real-time safe; returns the producer to its [`DvsInputPort`] when dropped.
pub struct InputFeeder {
    tx: Option<rtrb::Producer<f32>>,
    home: Slot,
    shared: Arc<SharedState>,
}

impl InputFeeder {
    /// Declare the input device's sample rate (the engine converts to its own rate).
    pub fn set_sample_rate(&mut self, rate: u32) {
        self.shared.dvs.input_rate.store(rate, Ordering::Relaxed);
    }

    /// Push interleaved samples with `channels` channels per frame (channels
    /// beyond four are ignored, missing ones are zero). If the ring cannot take
    /// the whole block it is dropped and counted as an overflow. Returns whether
    /// the block was queued.
    pub fn push_interleaved(&mut self, data: &[f32], channels: usize) -> bool {
        if channels == 0 {
            return false;
        }
        let frames = data.len() / channels;
        let dvs = &self.shared.dvs;
        dvs.input_block.store(frames.min(u32::MAX as usize) as u32, Ordering::Relaxed);
        let Some(tx) = self.tx.as_mut() else {
            return false;
        };
        if tx.is_abandoned() {
            return false;
        }
        let needed = frames.saturating_mul(INPUT_CHANNELS);
        if needed == 0 {
            return true;
        }
        let Ok(chunk) = tx.write_chunk_uninit(needed) else {
            dvs.input_overflows.fetch_add(1, Ordering::Relaxed);
            return false;
        };
        let iter = data
            .chunks_exact(channels)
            .flat_map(|f| (0..INPUT_CHANNELS).map(move |c| f.get(c).copied().unwrap_or(0.0)));
        chunk.fill_from_iter(iter);
        dvs.note_write(dvs.now_ns());
        true
    }
}

impl Drop for InputFeeder {
    fn drop(&mut self) {
        if let Some(tx) = self.tx.take() {
            *self.home.lock() = Some(tx);
        }
    }
}

/// Where the absolute-mode follower left the deck after the previous block.
#[derive(Debug, Clone, Copy, Default)]
struct Follow {
    active: bool,
    pos: f64,
    rate: f64,
    frames: usize,
    track: usize,
}

struct DeckDvs {
    mode: DvsMode,
    cfg: DvsDeckConfig,
    decoder: TimecodeDecoder,
    had_signal: bool,
    ramp_from: f64,
    ramp_left: usize,
    rate: f64,
    scope: [(f32, f32); SCOPE_POINTS],
    scope_pos: usize,
    decoded: bool,
    follow: Follow,
    user_jumps: u32,
}

/// Input conversion state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Run {
    /// Waiting for the ring to reach the target (start, after an underrun).
    Idle,
    /// Converting.
    Running,
    /// Fading out before dropping excess input.
    Skipping,
}

/// Engine-side DVS processor (lives on the audio thread).
pub struct Dvs {
    sample_rate: u32,
    rx: rtrb::Consumer<f32>,
    shared: Arc<SharedState>,
    raw: Vec<f32>,
    pairs: Vec<Vec<f32>>,
    silence: Vec<f32>,
    resampler: AdaptiveResampler<INPUT_CHANNELS>,
    drift: DriftController,
    in_rate: u32,
    run: Run,
    /// The last converted block carried input (possibly fading).
    flowing: bool,
    gain: f32,
    gain_step: f32,
    fill: f64,
    target: f64,
    underruns: u64,
    overruns: u64,
    ramp_frames: usize,
    decks: Vec<DeckDvs>,
}

impl Dvs {
    /// Create the DVS processor and the UI-side input port. Not real-time: builds the
    /// timecode position index on first use.
    pub fn new(
        sample_rate: u32,
        max_block: usize,
        decks: usize,
        shared: Arc<SharedState>,
    ) -> (Dvs, DvsInputPort) {
        let (tx, rx) = rtrb::RingBuffer::<f32>::new(INPUT_RING_FRAMES * INPUT_CHANNELS);
        let port = DvsInputPort { slot: Arc::new(Mutex::new(Some(tx))), shared: shared.clone() };
        let mut resampler = AdaptiveResampler::new();
        resampler.set_rates(sample_rate, sample_rate);
        let dvs = Dvs {
            sample_rate,
            rx,
            shared,
            raw: vec![0.0; (max_block + 1) * INPUT_CHANNELS],
            pairs: (0..INPUT_PAIRS).map(|_| vec![0.0; max_block * 2]).collect(),
            silence: vec![0.0; max_block * 2],
            resampler,
            drift: DriftController::new(DRIFT_BANDWIDTH_HZ, DRIFT_LIMIT),
            in_rate: sample_rate,
            run: Run::Idle,
            flowing: false,
            gain: 0.0,
            gain_step: (1.0 / (FADE_SECS * sample_rate.max(1) as f64)) as f32,
            fill: 0.0,
            target: 0.0,
            underruns: 0,
            overruns: 0,
            ramp_frames: ((SIGNAL_LOSS_RAMP_SECS * sample_rate as f64) as usize).max(1),
            decks: (0..decks)
                .map(|d| {
                    let cfg = DvsDeckConfig::for_deck(d);
                    DeckDvs {
                        mode: DvsMode::Off,
                        cfg,
                        decoder: TimecodeDecoder::new(sample_rate, cfg.timecode),
                        had_signal: false,
                        ramp_from: 0.0,
                        ramp_left: 0,
                        rate: 0.0,
                        scope: [(0.0, 0.0); SCOPE_POINTS],
                        scope_pos: 0,
                        decoded: false,
                        follow: Follow::default(),
                        user_jumps: 0,
                    }
                })
                .collect(),
        };
        (dvs, port)
    }

    /// Mode of a deck.
    pub fn mode(&self, deck: usize) -> DvsMode {
        self.decks.get(deck).map(|d| d.mode).unwrap_or_default()
    }

    /// Change a deck's mode.
    pub fn set_mode(&mut self, deck: usize, mode: DvsMode, decks: &mut [Deck]) {
        let (Some(dd), Some(k)) = (self.decks.get_mut(deck), decks.get_mut(deck)) else {
            return;
        };
        if dd.mode == mode {
            return;
        }
        dd.mode = mode;
        dd.ramp_left = 0;
        dd.follow = Follow::default();
        match mode {
            DvsMode::Relative | DvsMode::Absolute => {
                // Start from the current signal without a ramp.
                dd.had_signal = dd.decoder.signal();
                let pitch = mode == DvsMode::Relative && dd.cfg.software_pitch;
                k.set_external_rate(Some(dd.decoder.speed()), pitch);
            }
            DvsMode::Off | DvsMode::Through => k.set_external_rate(None, false),
        }
    }

    /// Cycle a deck's mode.
    pub fn cycle_mode(&mut self, deck: usize, decks: &mut [Deck]) {
        let abs = self.decks.get(deck).is_some_and(|d| d.cfg.timecode.format.has_position_code());
        let next = self.mode(deck).next(abs);
        self.set_mode(deck, next, decks);
    }

    /// Update a deck's settings.
    pub fn set_config(&mut self, deck: usize, cfg: DvsDeckConfig) {
        if let Some(dd) = self.decks.get_mut(deck) {
            if dd.cfg.input_pair != cfg.input_pair || dd.cfg.timecode.format != cfg.timecode.format {
                dd.decoder.reset();
            }
            dd.cfg = cfg;
            dd.decoder.set_config(cfg.timecode);
        }
    }

    /// Pop one 4-channel frame from the ring.
    fn pop(&mut self) -> Option<[f32; INPUT_CHANNELS]> {
        let chunk = self.rx.read_chunk(INPUT_CHANNELS).ok()?;
        let (a, b) = chunk.as_slices();
        let mut f = [0.0f32; INPUT_CHANNELS];
        for (d, s) in f.iter_mut().zip(a.iter().chain(b.iter())) {
            *d = if s.is_finite() { *s } else { 0.0 };
        }
        chunk.commit_all();
        Some(f)
    }

    fn skip_frames(&mut self, frames: usize) {
        let frames = frames.min(self.rx.slots() / INPUT_CHANNELS);
        if let Ok(chunk) = self.rx.read_chunk(frames * INPUT_CHANNELS) {
            chunk.commit_all();
        }
    }

    /// Buffered input in input frames: ring level plus what the device has captured since
    /// its last callback (at most one block).
    fn virtual_fill(&self, now: u64, block: usize) -> f64 {
        let ring = (self.rx.slots() / INPUT_CHANNELS) as f64;
        let since = match self.shared.dvs.last_write() {
            Some(t) if now > t => (now - t) as f64 * 1e-9,
            _ => 0.0,
        };
        ring + (since * self.in_rate as f64).min(block as f64)
    }

    /// Convert `n` frames of input to the engine rate into `raw`.
    fn pull(&mut self, n: usize) {
        let dvs = &self.shared.dvs;
        let in_rate = match dvs.input_rate.load(Ordering::Relaxed) {
            0 => self.sample_rate,
            r => r.clamp(1000, 768_000),
        };
        if in_rate != self.in_rate {
            self.in_rate = in_rate;
            self.resampler.set_rates(in_rate, self.sample_rate);
            self.drift.reset();
            self.run = Run::Idle;
        }
        let now = dvs.now_ns();
        let block = (dvs.input_block.load(Ordering::Relaxed) as usize).max(64);
        let ratio = self.resampler.nominal_ratio();
        let max_target = (INPUT_RING_FRAMES / 2) as f64;
        self.target = (block as f64 + n as f64 * ratio + SAFETY_SECS * in_rate as f64).min(max_target);
        self.fill = self.virtual_fill(now, block);
        let dt = n as f64 / self.sample_rate as f64;
        match self.run {
            Run::Idle => {
                if self.fill >= self.target + n as f64 * ratio {
                    let excess = (self.fill - self.target).max(0.0) as usize;
                    self.skip_frames(excess);
                    self.resampler.reset();
                    self.drift.reset();
                    self.run = Run::Running;
                }
            }
            Run::Running => {
                let over = self.target + (OVERRUN_SECS * in_rate as f64).max(2.0 * block as f64);
                if self.fill > over {
                    self.run = Run::Skipping;
                } else {
                    let err = (self.fill - self.target) / in_rate as f64;
                    let corr = self.drift.update(err, dt);
                    self.resampler.set_correction(corr);
                }
            }
            Run::Skipping => {}
        }

        self.flowing = self.gain > 0.0;
        for f in 0..n {
            let mut fresh = false;
            let y = if self.run == Run::Idle {
                self.resampler.current()
            } else {
                let mut ok = true;
                while self.resampler.needs_input() {
                    match self.pop() {
                        Some(fr) => self.resampler.push(fr),
                        None => {
                            ok = false;
                            break;
                        }
                    }
                }
                if ok {
                    fresh = true;
                    self.resampler.produce()
                } else {
                    // Ran dry: fade out from the last value and wait for the target again.
                    self.underruns += 1;
                    self.run = Run::Idle;
                    self.resampler.current()
                }
            };
            let want = if fresh && self.run == Run::Running { 1.0 } else { 0.0 };
            self.gain = if self.gain < want {
                (self.gain + self.gain_step).min(want)
            } else {
                (self.gain - self.gain_step).max(want)
            };
            if self.run == Run::Skipping && self.gain <= 0.0 {
                let fill = self.virtual_fill(now, block);
                self.skip_frames((fill - self.target).max(0.0) as usize);
                self.resampler.reset();
                self.overruns += 1;
                self.run = Run::Running;
            }
            self.flowing |= self.gain > 0.0;
            let s = f * INPUT_CHANNELS;
            if let Some(dst) = self.raw.get_mut(s..s + INPUT_CHANNELS) {
                for (d, v) in dst.iter_mut().zip(y) {
                    *d = v * self.gain;
                }
            }
        }
        self.fill = self.virtual_fill(now, block);
    }

    /// Whether the last converted block carried input.
    fn active(&self) -> bool {
        self.flowing
    }

    /// Run before the decks render a block: read the input, decode timecode and
    /// set each Relative / Absolute deck's external rate (and position).
    pub fn begin_block(&mut self, n: usize, decks: &mut [Deck]) {
        let n = n.min(self.silence.len() / 2);
        let any = self.decks.iter().any(|d| d.cfg.input_pair.is_some() || d.mode != DvsMode::Off);
        if !any {
            return;
        }
        self.pull(n);
        for f in 0..n {
            for p in 0..INPUT_PAIRS {
                self.pairs[p][f * 2] = self.raw[f * INPUT_CHANNELS + p * 2];
                self.pairs[p][f * 2 + 1] = self.raw[f * INPUT_CHANNELS + p * 2 + 1];
            }
        }
        let active = self.active();
        let ramp_frames = self.ramp_frames;
        let sr = self.sample_rate as f64;
        for (i, dd) in self.decks.iter_mut().enumerate() {
            let input = match dd.cfg.input_pair {
                Some(p) if active => self.pairs.get(p as usize).map(|b| &b[..n * 2]),
                _ => None,
            };
            dd.decoded = input.is_some() || dd.mode != DvsMode::Off;
            if !dd.decoded {
                continue;
            }
            let buf = input.unwrap_or(&self.silence[..n * 2]);
            for fr in buf.as_chunks::<2>().0 {
                dd.decoder.process_sample(fr[0], fr[1]);
                dd.scope[dd.scope_pos] = dd.decoder.scope_point();
                dd.scope_pos = (dd.scope_pos + 1) % SCOPE_POINTS;
            }
            if dd.mode != DvsMode::Relative && dd.mode != DvsMode::Absolute {
                continue;
            }
            let Some(k) = decks.get_mut(i) else {
                continue;
            };
            if dd.mode == DvsMode::Absolute && dd.follow.active && Self::user_moved(dd, k, sr) {
                // The record cannot follow a jump made on the deck: continue relative.
                dd.mode = DvsMode::Relative;
                dd.follow = Follow::default();
                dd.user_jumps = dd.user_jumps.saturating_add(1);
            }
            let absolute = dd.mode == DvsMode::Absolute;
            let signal = dd.decoder.signal();
            let speed = if absolute { dd.decoder.corrected_speed() } else { dd.decoder.speed() };
            if signal {
                dd.rate = speed;
                dd.had_signal = true;
                dd.ramp_left = 0;
            } else {
                if dd.had_signal {
                    // Signal lost: spin down like a platter instead of clicking to a stop.
                    dd.had_signal = false;
                    dd.ramp_from = if absolute { dd.rate } else { dd.decoder.last_good_speed() };
                    dd.ramp_left = ramp_frames;
                }
                dd.ramp_left = dd.ramp_left.saturating_sub(n);
                dd.rate = dd.ramp_from * dd.ramp_left as f64 / ramp_frames as f64;
            }
            let record = if absolute { dd.decoder.position_secs() } else { None };
            match record {
                Some(rec) => {
                    let rate = Self::follow_needle(dd, k, rec, n, sr);
                    k.set_external_rate(Some(rate), false);
                }
                None => {
                    dd.follow.active = false;
                    k.set_external_rate(Some(dd.rate), !absolute && dd.cfg.software_pitch);
                }
            }
        }
    }

    /// Whether the deck's playhead moved by itself since the follower last placed it (hot
    /// cue, seek, beat jump, loop) rather than by the rate the follower set.
    fn user_moved(dd: &DeckDvs, k: &Deck, sr: f64) -> bool {
        let track = k.track().map(|t| Arc::as_ptr(t) as usize).unwrap_or(0);
        if track != dd.follow.track {
            return false; // a new track: follow the needle into it
        }
        if k.loop_state().active {
            return true;
        }
        let expected = dd.follow.pos + dd.follow.rate * dd.follow.frames as f64;
        let max = (k.frames() - 1.0).max(0.0);
        (k.position() - expected.clamp(0.0, max)).abs() > USER_JUMP_SECS * sr
    }

    /// Place the deck at the needle position; returns the rate to play at.
    fn follow_needle(dd: &mut DeckDvs, k: &mut Deck, record_secs: f64, n: usize, sr: f64) -> f64 {
        let frames = k.frames();
        let end = (frames - 1.0).max(0.0);
        let target = (record_secs - LEAD_IN_SECS) * sr;
        let mut pos = k.position();
        let rate = if frames <= 0.0 {
            0.0
        } else if target < 0.0 {
            // Lead-in: wait at the start.
            if pos > 0.0 {
                k.seek(0.0);
                pos = 0.0;
            }
            0.0
        } else if target >= end {
            // Past the end of the track: wait at the end.
            if pos < end {
                k.seek(end);
                pos = end;
            }
            0.0
        } else {
            let err = target - pos;
            if err.abs() > JUMP_SECS * sr {
                k.seek(target);
                pos = target;
                dd.rate
            } else {
                let limit = CORRECT_LIMIT * dd.rate.abs();
                dd.rate + (err / (CORRECT_TAU_SECS * sr)).clamp(-limit, limit)
            }
        };
        dd.follow = Follow {
            active: true,
            pos,
            rate,
            frames: n,
            track: k.track().map(|t| Arc::as_ptr(t) as usize).unwrap_or(0),
        };
        rate
    }

    /// Render a deck in Through mode. Returns `false` when the deck is not in
    /// Through mode (the caller renders the track as usual).
    pub fn render_through(&self, deck: usize, k: &mut Deck, out: &mut [f32]) -> bool {
        let Some(dd) = self.decks.get(deck) else {
            return false;
        };
        if dd.mode != DvsMode::Through {
            return false;
        }
        let n = out.len().min(self.silence.len());
        let input = match dd.cfg.input_pair {
            Some(p) if self.active() => self.pairs.get(p as usize).map(|b| &b[..n]),
            _ => None,
        };
        k.process_through(input.unwrap_or(&self.silence[..n]), out);
        true
    }

    /// Publish state for the UI.
    pub fn publish(&self, st: &DvsShared) {
        st.input_active.store(self.run == Run::Running, Ordering::Relaxed);
        st.input_underruns.store(self.underruns, Ordering::Relaxed);
        st.input_overruns.store(self.overruns, Ordering::Relaxed);
        st.input_xruns.store(self.underruns + self.overruns, Ordering::Relaxed);
        st.input_fill.store(self.fill.clamp(0.0, u32::MAX as f64) as u32, Ordering::Relaxed);
        let ms = 1000.0 / self.in_rate.max(1) as f64;
        st.input_latency_ms.set((self.fill * ms) as f32);
        st.input_target_ms.set((self.target * ms) as f32);
        st.input_correction.set(self.drift.correction() as f32);
        for (dd, s) in self.decks.iter().zip(st.decks.iter()) {
            s.mode.store(dd.mode.to_u8(), Ordering::Relaxed);
            s.user_jumps.store(dd.user_jumps, Ordering::Relaxed);
            s.following.store(dd.mode == DvsMode::Absolute && dd.follow.active, Ordering::Relaxed);
            let pd = dd.decoder.position_decoder();
            s.locks.store(pd.locks(), Ordering::Relaxed);
            let wiring = pd.wiring().and_then(|w| WIRINGS.iter().position(|x| *x == w));
            s.wiring.store(wiring.map(|i| i as u8 + 1).unwrap_or(0), Ordering::Relaxed);
            if !dd.decoded {
                s.signal.store(false, Ordering::Relaxed);
                s.speed.set(0.0);
                s.level_db.set(-120.0);
                s.quality.set(0.0);
                s.position_status.store(status_to_u8(dd.decoder.position_status()), Ordering::Relaxed);
                s.record_secs.set(f64::NAN);
                s.confidence.set(0.0);
                continue;
            }
            s.signal.store(dd.decoder.signal(), Ordering::Relaxed);
            let speed =
                if dd.mode == DvsMode::Absolute { dd.decoder.corrected_speed() } else { dd.decoder.speed() };
            s.speed.set(speed as f32);
            s.level_db.set(dd.decoder.level_db());
            s.quality.set(dd.decoder.quality());
            s.position_status.store(status_to_u8(dd.decoder.position_status()), Ordering::Relaxed);
            s.record_secs.set(dd.decoder.position_secs().unwrap_or(f64::NAN));
            s.confidence.set(dd.decoder.position_confidence());
            for (p, a) in dd.scope.iter().zip(s.scope.iter()) {
                a.0.set(p.0);
                a.1.set(p.1);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::Command;
    use crate::engine::{Engine, EngineHandle};
    use crate::track::Track;
    use djcraft_analysis::TempoMap;
    use djcraft_dsp::timecode::TimecodeGenerator;

    const SR: u32 = 48_000;
    const BLOCK: usize = 256;

    fn track(secs: f64) -> Arc<Track> {
        let frames = (SR as f64 * secs) as usize;
        let mut t = Track::silent(frames, SR);
        for i in 0..frames {
            let s = (2.0 * std::f32::consts::PI * 440.0 * i as f32 / SR as f32).sin() * 0.5;
            t.samples[i * 2] = s;
            t.samples[i * 2 + 1] = s;
        }
        t.beatgrid = TempoMap::constant(120.0, 0.0).map(Arc::new);
        Arc::new(t)
    }

    struct Rig {
        engine: Engine,
        handle: EngineHandle,
        feeder: InputFeeder,
        gen: TimecodeGenerator,
        out: Vec<f32>,
        input: Vec<f32>,
        /// Simulated time (ns) driving both callbacks' timing.
        clock: u64,
    }

    impl Rig {
        fn new() -> Rig {
            let (engine, handle) = Engine::new(SR);
            let feeder = handle.dvs_input().take_feeder().unwrap();
            assert!(handle.dvs_input().take_feeder().is_none(), "producer is exclusive");
            let gen = TimecodeGenerator::for_config(&TimecodeConfig::default(), SR);
            handle.shared().dvs.set_clock(Some(0));
            let rig = Rig {
                engine,
                handle,
                feeder,
                gen,
                out: vec![0.0; BLOCK * 2],
                input: vec![0.0; BLOCK * 2],
                clock: 0,
            };
            rig.handle.send(Command::LoadTrack(0, track(20.0)));
            rig.handle.send(Command::SetCrossfader(0.0));
            rig.handle.send(Command::SetDvsMode(0, DvsMode::Relative));
            rig
        }

        /// Push one block of timecode at `speed` (`None` = silence) on inputs 1/2,
        /// then render one output block.
        fn step(&mut self, speed: Option<f64>) {
            match speed {
                Some(s) => self.gen.render(s, &mut self.input),
                None => self.input.iter_mut().for_each(|x| *x = 0.0),
            }
            assert!(self.feeder.push_interleaved(&self.input, 2));
            self.render();
        }

        /// Render one output block, advancing the simulated clock by its duration.
        fn render(&mut self) {
            self.clock += BLOCK as u64 * 1_000_000_000 / SR as u64;
            self.handle.shared().dvs.set_clock(Some(self.clock));
            self.engine.process(&mut self.out, 2);
        }

        fn run(&mut self, secs: f64, speed: Option<f64>) {
            let blocks = (secs * SR as f64 / BLOCK as f64).round() as usize;
            for _ in 0..blocks {
                self.step(speed);
            }
        }

        fn pos(&self) -> f64 {
            self.engine.deck(0).unwrap().position()
        }
    }

    fn assert_rate(speed: f64) {
        let mut rig = Rig::new();
        rig.run(0.3, Some(speed));
        let st = &rig.handle.shared().dvs.decks[0];
        assert!(st.signal.load(Ordering::Relaxed));
        assert_eq!(st.mode(), DvsMode::Relative);
        assert!((st.speed.get() as f64 - speed).abs() < 0.01 * speed.abs());
        let p0 = rig.pos();
        rig.run(1.0, Some(speed));
        let advanced = (rig.pos() - p0) / SR as f64;
        assert!((advanced - speed).abs() < 0.01 * speed.abs(), "speed {speed}: advanced {advanced}");
        assert_eq!(rig.handle.shared().decks[0].playing.load(Ordering::Relaxed), speed != 0.0);
    }

    #[test]
    fn timecode_drives_position_at_nominal_and_half_speed() {
        assert_rate(1.0);
        assert_rate(0.5);
        assert_rate(1.7);
    }

    #[test]
    fn reverse_and_scratch() {
        let mut rig = Rig::new();
        rig.handle.send(Command::Seek(0, 5.0 * SR as f64));
        rig.run(0.3, Some(1.0));
        let p0 = rig.pos();
        rig.run(0.5, Some(-1.0));
        let moved = (rig.pos() - p0) / SR as f64;
        assert!((moved + 0.5).abs() < 0.02, "moved {moved}");
        // Back-and-forth scratch returns close to where it started.
        let p1 = rig.pos();
        for _ in 0..4 {
            rig.run(0.1, Some(2.0));
            rig.run(0.1, Some(-2.0));
        }
        assert!((rig.pos() - p1).abs() < 0.02 * SR as f64, "drift {}", rig.pos() - p1);
    }

    #[test]
    fn signal_loss_ramps_to_a_stop() {
        let mut rig = Rig::new();
        rig.run(0.3, Some(1.0));
        let p0 = rig.pos();
        rig.run(0.5, None);
        let coasted = (rig.pos() - p0) / SR as f64;
        // Ramp from 1.0 to 0 over 0.15 s ≈ 0.075 s of travel (+ detection delay).
        assert!(coasted > 0.05 && coasted < 0.12, "coasted {coasted}");
        let st = rig.handle.shared();
        assert!(!st.dvs.decks[0].signal.load(Ordering::Relaxed));
        assert!(!st.decks[0].playing.load(Ordering::Relaxed));
        // Stays stopped while there is no signal.
        let p1 = rig.pos();
        rig.run(0.2, None);
        assert_eq!(rig.pos(), p1);
        // Dropping the needle again resumes.
        rig.run(0.3, Some(1.0));
        assert!(rig.pos() > p1 + 0.2 * SR as f64);
    }

    #[test]
    fn hot_cues_and_loops_work_while_record_spins() {
        let mut rig = Rig::new();
        rig.handle.send(Command::SetQuantize(0, false)); // jump exactly, no phase keeping
        rig.handle.send(Command::SetHotCue(0, 0, 2.0 * SR as f64));
        rig.run(0.3, Some(1.0));
        rig.handle.send(Command::HotCue(0, 0));
        rig.run(0.25, Some(1.0));
        let p = rig.pos() / SR as f64;
        assert!((p - 2.25).abs() < 0.02, "pos {p}");
        rig.handle.send(Command::AutoLoop(0, 1.0)); // 0.5 s at 120 BPM
        rig.run(2.0, Some(1.0));
        let st = &rig.handle.shared().decks[0];
        assert!(st.loop_active.load(Ordering::Relaxed));
        let p = rig.pos();
        assert!(p >= st.loop_start.get() && p < st.loop_end.get());
    }

    #[test]
    fn software_pitch_multiplies_and_mode_off_restores_transport() {
        let mut rig = Rig::new();
        rig.handle.send(Command::SetTempo(0, 1.2));
        rig.run(0.3, Some(1.0));
        let p0 = rig.pos();
        rig.run(0.5, Some(1.0));
        assert!(((rig.pos() - p0) / SR as f64 - 0.5).abs() < 0.01, "timecode has full control");
        let mut cfg = DvsDeckConfig::for_deck(0);
        cfg.software_pitch = true;
        rig.handle.send(Command::SetDvsConfig(0, cfg));
        rig.run(0.1, Some(1.0));
        let p0 = rig.pos();
        rig.run(0.5, Some(1.0));
        assert!(((rig.pos() - p0) / SR as f64 - 0.6).abs() < 0.01);
        // Back to internal: keeps playing at the tempo slider.
        rig.handle.send(Command::CycleDvsMode(0)); // → Through
        rig.handle.send(Command::CycleDvsMode(0)); // → Off
        rig.run(0.1, None);
        let p0 = rig.pos();
        rig.run(0.5, None);
        assert!(((rig.pos() - p0) / SR as f64 - 0.6).abs() < 0.01);
        assert_eq!(rig.handle.shared().dvs.decks[0].mode(), DvsMode::Off);
    }

    #[test]
    fn keylock_engages_near_nominal_only() {
        let mut rig = Rig::new();
        rig.handle.send(Command::SetKeyLock(0, true));
        rig.run(0.5, Some(1.02));
        let p0 = rig.pos();
        rig.run(0.5, Some(1.02));
        assert!(((rig.pos() - p0) / SR as f64 - 0.51).abs() < 0.02);
        let p0 = rig.pos();
        rig.run(0.5, Some(-1.0));
        assert!(((rig.pos() - p0) / SR as f64 + 0.5).abs() < 0.03);
    }

    #[test]
    fn through_mode_passes_input_to_master() {
        let (mut engine, handle) = Engine::new(SR);
        let mut feeder = handle.dvs_input().take_feeder().unwrap();
        handle.send(Command::SetDvsMode(1, DvsMode::Through));
        handle.send(Command::SetCrossfader(0.5));
        handle.send(Command::SetMasterVolume(1.0));
        // 4-channel input: a 300 Hz tone on inputs 3/4 (deck B), silence on 1/2.
        let mut input = vec![0.0f32; BLOCK * 4];
        let mut out = vec![0.0f32; BLOCK * 2];
        let mut n = 0usize;
        let mut rms = 0.0;
        for b in 0..100 {
            for f in input.as_chunks_mut::<4>().0 {
                let v = (2.0 * std::f32::consts::PI * 300.0 * n as f32 / SR as f32).sin() * 0.5;
                f[2] = v;
                f[3] = v;
                n += 1;
            }
            feeder.push_interleaved(&input, 4);
            engine.process(&mut out, 2);
            if b >= 90 {
                rms += out.iter().map(|s| s * s).sum::<f32>() / out.len() as f32;
            }
        }
        let rms = (rms / 10.0).sqrt();
        assert!(rms > 0.1, "rms {rms}");
        assert!(handle.shared().dvs.input_active.load(Ordering::Relaxed));
        assert!(handle.shared().decks[1].peak_l.get() > 0.2);
        // Deck A (Off, inputs 1/2 silent) stays silent; leaving Through silences B.
        handle.send(Command::SetDvsMode(1, DvsMode::Off));
        for _ in 0..20 {
            feeder.push_interleaved(&input, 4);
            engine.process(&mut out, 2);
        }
        assert!(out.iter().all(|s| s.abs() < 1e-3));
    }

    #[test]
    fn drift_and_xruns_are_absorbed() {
        let mut rig = Rig::new();
        rig.run(0.3, Some(1.0));
        // Input clock ≈ 0.2 % fast: one extra frame every other block.
        for i in 0..2000 {
            rig.step(Some(1.0));
            if i % 2 == 0 {
                let (l, r) = rig.gen.next(1.0);
                rig.feeder.push_interleaved(&[l, r], 2);
            }
        }
        let st = rig.handle.shared().clone();
        let fill = st.dvs.input_fill.load(Ordering::Relaxed) as usize;
        assert!(fill < 2048, "fill grew to {fill}");
        assert!(st.dvs.decks[0].signal.load(Ordering::Relaxed));
        assert!((st.dvs.decks[0].speed.get() - 1.0).abs() < 0.02);
        assert_eq!(st.dvs.total_xruns(), 0);
        // A stalled input (six missing blocks, more than the safety margin) is an xrun, not a
        // crash; decoding recovers.
        for _ in 0..6 {
            rig.render();
        }
        rig.run(0.2, Some(1.0));
        assert!(st.dvs.total_xruns() >= 1);
        assert!(st.dvs.decks[0].signal.load(Ordering::Relaxed));
    }

    #[test]
    fn no_input_leaves_decks_working() {
        let (mut engine, handle) = Engine::new(SR);
        handle.send(Command::LoadTrack(0, track(5.0)));
        handle.send(Command::Play(0));
        let mut out = vec![0.0f32; BLOCK * 2];
        for _ in 0..50 {
            engine.process(&mut out, 2);
        }
        assert!(engine.deck(0).unwrap().position() > 10_000.0);
        let st = handle.shared();
        assert!(!st.dvs.input_active.load(Ordering::Relaxed));
        assert_eq!(st.dvs.total_xruns(), 0);
        // Relative mode without input: the deck waits for the record.
        handle.send(Command::SetDvsMode(0, DvsMode::Relative));
        for _ in 0..50 {
            engine.process(&mut out, 2);
        }
        assert!(!st.decks[0].playing.load(Ordering::Relaxed));
        // Feeder returns the producer when dropped.
        let f = handle.dvs_input().take_feeder();
        assert!(f.is_some());
        drop(f);
        assert!(handle.dvs_input().take_feeder().is_some());
    }

    // ------------------------------------------------------------ input resampling

    struct DriftRun {
        /// Worst decoded-speed error after settling.
        worst_speed: f64,
        /// Largest and smallest buffered input after settling (ms) and the target (ms).
        max_ms: f32,
        min_ms: f32,
        target_ms: f32,
        xruns_after_settle: u64,
        correction: f32,
    }

    /// Event simulation of two devices on separate clocks: the input at `in_rate` nominal,
    /// really `in_rate · (1 + drift)` against the output clock, delivering 10 ms blocks; the
    /// engine at 48 kHz rendering 256-frame blocks. The record plays at exactly 1.0×.
    fn simulate(in_rate: u32, drift: f64, secs: f64, settle: f64) -> DriftRun {
        let (mut engine, handle) = Engine::new(SR);
        let dvs = &handle.shared().dvs;
        dvs.set_clock(Some(0));
        let mut feeder = handle.dvs_input().take_feeder().unwrap();
        feeder.set_sample_rate(in_rate);
        handle.send(Command::LoadTrack(0, track(30.0)));
        handle.send(Command::SetDvsMode(0, DvsMode::Relative));
        let real_in = in_rate as f64 * (1.0 + drift);
        // Carrier per input sample as the drifting device captures it.
        let mut gen = TimecodeGenerator::new(1000.0 * in_rate as f64 / real_in, in_rate);
        let in_block = (in_rate / 100) as usize;
        let mut input = vec![0.0f32; in_block * 2];
        let mut out = vec![0.0f32; BLOCK * 2];
        let (mut t_in, mut t_out) = (in_block as f64 / real_in, BLOCK as f64 / SR as f64);
        let mut run = DriftRun {
            worst_speed: 0.0,
            max_ms: 0.0,
            min_ms: f32::MAX,
            target_ms: 0.0,
            xruns_after_settle: 0,
            correction: 0.0,
        };
        let mut xruns_at_settle = None;
        while t_out < secs {
            if t_in <= t_out {
                dvs.set_clock(Some((t_in * 1e9) as u64));
                gen.render(1.0, &mut input);
                feeder.push_interleaved(&input, 2);
                t_in += in_block as f64 / real_in;
            } else {
                dvs.set_clock(Some((t_out * 1e9) as u64));
                engine.process(&mut out, 2);
                t_out += BLOCK as f64 / SR as f64;
                if t_out > settle {
                    let x = *xruns_at_settle.get_or_insert(dvs.total_xruns());
                    run.xruns_after_settle = dvs.total_xruns() - x;
                    let speed = dvs.decks[0].speed.get() as f64;
                    run.worst_speed = run.worst_speed.max((speed - 1.0).abs());
                    let ms = dvs.input_latency_ms.get();
                    run.max_ms = run.max_ms.max(ms);
                    run.min_ms = run.min_ms.min(ms);
                    run.target_ms = dvs.input_target_ms.get();
                    run.correction = dvs.input_correction.get();
                }
            }
        }
        run
    }

    #[test]
    fn input_at_other_rates_with_clock_drift_decodes_true_speed() {
        for in_rate in [44_100, 48_000, 88_200, 96_000] {
            for drift in [0.005, -0.005] {
                let r = simulate(in_rate, drift, 8.0, 4.0);
                let what = format!("{in_rate} Hz, drift {drift:+}");
                // The loop has absorbed the drift: the record reads 1.0× within 0.3 %.
                assert!(r.worst_speed < 0.003, "{what}: speed off by {}", r.worst_speed);
                assert!(
                    (r.correction as f64 - drift).abs() < 0.1 * drift.abs(),
                    "{what}: correction {}",
                    r.correction
                );
                // Latency stays near its target and the input never runs dry or over.
                assert!(
                    r.max_ms < r.target_ms + 10.0 && r.min_ms > r.target_ms - 10.0,
                    "{what}: {} – {} ms around {} ms",
                    r.min_ms,
                    r.max_ms,
                    r.target_ms
                );
                assert!(r.max_ms < 60.0, "{what}: latency {} ms", r.max_ms);
                assert_eq!(r.xruns_after_settle, 0, "{what}");
            }
        }
    }

    /// Largest step between consecutive output samples (a click shows as a big step).
    fn max_step(out: &[f32], prev: &mut f32) -> f32 {
        let mut worst: f32 = 0.0;
        for f in out.as_chunks::<2>().0 {
            worst = worst.max((f[0] - *prev).abs());
            *prev = f[0];
        }
        worst
    }

    #[test]
    fn underrun_and_overrun_fade_instead_of_clicking() {
        let (mut engine, handle) = Engine::new(SR);
        let dvs = &handle.shared().dvs;
        dvs.set_clock(Some(0));
        let mut feeder = handle.dvs_input().take_feeder().unwrap();
        feeder.set_sample_rate(44_100);
        handle.send(Command::SetDvsMode(0, DvsMode::Through));
        handle.send(Command::SetCrossfader(0.0));
        handle.send(Command::SetMasterVolume(1.0));
        let in_block = 441usize;
        let mut input = vec![0.0f32; in_block * 2];
        let mut out = vec![0.0f32; BLOCK * 2];
        let mut n_in = 0u64;
        let (mut t_in, mut t_out) = (0.01, BLOCK as f64 / SR as f64);
        let mut prev = 0.0f32;
        let mut worst: f32 = 0.0;
        let mut loudest: f32 = 0.0;
        // 200 Hz tone at −12 dBFS; the input stalls for 60 ms at 1 s and delivers 150 ms at
        // once at 2 s.
        while t_out < 3.0 {
            if t_in <= t_out {
                dvs.set_clock(Some((t_in * 1e9) as u64));
                let stalled = (1.0..1.06).contains(&t_in);
                let burst = if (2.0..2.01).contains(&t_in) { 16 } else { 1 };
                for _ in 0..burst {
                    for f in input.as_chunks_mut::<2>().0 {
                        let v = (std::f64::consts::TAU * 200.0 * n_in as f64 / 44_100.0).sin() as f32 * 0.25;
                        f[0] = v;
                        f[1] = v;
                        n_in += 1;
                    }
                    if !stalled {
                        feeder.push_interleaved(&input, 2);
                    }
                }
                t_in += 0.01;
            } else {
                dvs.set_clock(Some((t_out * 1e9) as u64));
                engine.process(&mut out, 2);
                if t_out > 0.2 {
                    worst = worst.max(max_step(&out, &mut prev));
                    loudest = loudest.max(out.iter().fold(0.0f32, |m, s| m.max(s.abs())));
                } else {
                    prev = out[out.len() - 2];
                }
                t_out += BLOCK as f64 / SR as f64;
            }
        }
        assert!(loudest > 0.1, "the tone came through ({loudest})");
        // A 200 Hz sine at this level moves at most ≈ 0.007 per sample; fades stay close to it.
        assert!(worst < 0.03, "click: step of {worst}");
        assert!(dvs.input_underruns.load(Ordering::Relaxed) >= 1);
        assert!(dvs.input_overruns.load(Ordering::Relaxed) >= 1);
        // Back to normal latency after the burst.
        assert!(dvs.input_latency_ms.get() < dvs.input_target_ms.get() + 15.0);
        assert!(dvs.input_active.load(Ordering::Relaxed));
    }

    // ------------------------------------------------------------ absolute mode

    use djcraft_dsp::timecode::TimecodeFormat;
    use djcraft_dsp::timecode_position::CodeGenerator;

    struct AbsRig {
        rig: Rig,
        code: CodeGenerator,
    }

    impl AbsRig {
        fn new() -> AbsRig {
            let rig = Rig::new();
            let mut cfg = DvsDeckConfig::for_deck(0);
            cfg.timecode.format = TimecodeFormat::DjCraft;
            rig.handle.send(Command::SetDvsConfig(0, cfg));
            rig.handle.send(Command::SetDvsMode(0, DvsMode::Absolute));
            AbsRig { rig, code: CodeGenerator::new(SR) }
        }

        fn run(&mut self, secs: f64, speed: f64) {
            let blocks = (secs * SR as f64 / BLOCK as f64).round() as usize;
            for _ in 0..blocks {
                self.code.render(speed, &mut self.rig.input);
                assert!(self.rig.feeder.push_interleaved(&self.rig.input, 2));
                self.rig.render();
            }
        }

        fn secs(&self) -> f64 {
            self.rig.pos() / SR as f64
        }

        fn shared(&self) -> &DvsDeckShared {
            &self.rig.handle.shared().dvs.decks[0]
        }
    }

    #[test]
    fn needle_drops_move_the_playhead() {
        let mut a = AbsRig::new();
        a.code.seek_secs(LEAD_IN_SECS + 7.5);
        a.run(0.3, 1.0);
        assert!(a.shared().following.load(Ordering::Relaxed));
        assert_eq!(a.shared().position_status(), PositionStatus::Locked);
        assert_eq!(a.shared().wiring(), Some(Wiring::Normal));
        let want = a.code.record_secs() - LEAD_IN_SECS;
        assert!((a.secs() - want).abs() < 0.005, "deck {} needle {want}", a.secs());
        // Lift and drop the needle elsewhere, backwards in the track.
        a.run(0.1, 0.0);
        a.code.seek_secs(LEAD_IN_SECS + 3.25);
        a.run(0.25, 1.0);
        let want = a.code.record_secs() - LEAD_IN_SECS;
        assert!((a.secs() - want).abs() < 0.005, "deck {} needle {want}", a.secs());
        assert!(a.shared().locks.load(Ordering::Relaxed) >= 2);
        // Played on, the deck stays with the needle.
        a.run(1.0, 1.0);
        let want = a.code.record_secs() - LEAD_IN_SECS;
        assert!((a.secs() - want).abs() < 0.005, "deck {} needle {want}", a.secs());
    }

    #[test]
    fn lead_in_waits_at_the_start_and_the_end_holds() {
        let mut a = AbsRig::new();
        a.code.seek_secs(0.5);
        a.run(0.5, 1.0);
        assert!(a.secs() < 0.001, "deck moved in the lead-in: {}", a.secs());
        assert!(!a.rig.handle.shared().decks[0].playing.load(Ordering::Relaxed));
        // The needle leaves the lead-in: the track starts.
        a.run(1.3, 1.0);
        let want = a.code.record_secs() - LEAD_IN_SECS;
        assert!(want > 0.2 && (a.secs() - want).abs() < 0.005, "deck {} needle {want}", a.secs());
        // Past the end of the 20 s track: the deck waits at its end, silent.
        a.code.seek_secs(LEAD_IN_SECS + 25.0);
        a.run(0.3, 1.0);
        assert!(a.secs() > 19.9, "deck at {}", a.secs());
        assert!(!a.rig.handle.shared().decks[0].playing.load(Ordering::Relaxed));
    }

    #[test]
    fn user_jump_switches_to_relative_and_reversed_wiring_is_corrected() {
        let mut a = AbsRig::new();
        a.code.seek_secs(LEAD_IN_SECS + 5.0);
        a.run(0.3, 1.0);
        a.rig.handle.send(Command::SetQuantize(0, false));
        a.rig.handle.send(Command::SetHotCue(0, 0, 12.0 * SR as f64));
        a.rig.handle.send(Command::HotCue(0, 0));
        a.run(0.2, 1.0);
        let sh = a.shared();
        assert_eq!(sh.mode(), DvsMode::Relative);
        assert_eq!(sh.user_jumps.load(Ordering::Relaxed), 1);
        assert!((a.secs() - 12.2).abs() < 0.02, "deck {}", a.secs());

        // Channels swapped: the decoder reads reverse play, the position code says forward.
        let mut a = AbsRig::new();
        a.code.seek_secs(LEAD_IN_SECS + 5.0);
        let blocks = (0.5 * SR as f64 / BLOCK as f64) as usize;
        for _ in 0..blocks {
            a.code.render(1.0, &mut a.rig.input);
            for f in a.rig.input.as_chunks_mut::<2>().0 {
                f.swap(0, 1);
            }
            a.rig.feeder.push_interleaved(&a.rig.input, 2);
            a.rig.render();
        }
        assert_eq!(a.shared().wiring(), Some(Wiring::Swapped));
        let want = a.code.record_secs() - LEAD_IN_SECS;
        assert!((a.secs() - want).abs() < 0.005, "deck {} needle {want}", a.secs());
        assert!(a.shared().speed.get() > 0.99);
    }

    #[test]
    fn without_the_position_code_absolute_falls_back_to_relative() {
        // A plain carrier: speed and direction follow, the position is never guessed.
        let mut rig = Rig::new();
        let mut cfg = DvsDeckConfig::for_deck(0);
        cfg.timecode.format = TimecodeFormat::DjCraft;
        rig.handle.send(Command::SetDvsConfig(0, cfg));
        rig.handle.send(Command::SetDvsMode(0, DvsMode::Absolute));
        rig.gen = TimecodeGenerator::new(2000.0, SR);
        rig.handle.send(Command::Seek(0, 4.0 * SR as f64));
        rig.run(0.3, Some(1.0));
        let p0 = rig.pos();
        rig.run(1.0, Some(1.0));
        assert!(((rig.pos() - p0) / SR as f64 - 1.0).abs() < 0.01);
        let sh = &rig.handle.shared().dvs.decks[0];
        assert_eq!(sh.mode(), DvsMode::Absolute);
        assert!(!sh.following.load(Ordering::Relaxed));
        assert_eq!(sh.position_status(), PositionStatus::Searching);
        assert_eq!(sh.record_position(), None);
        // Cycling skips absolute mode for a timecode without a position code.
        rig.handle.send(Command::SetDvsConfig(0, DvsDeckConfig::for_deck(0)));
        rig.handle.send(Command::SetDvsMode(0, DvsMode::Off));
        rig.handle.send(Command::CycleDvsMode(0));
        rig.run(0.01, None);
        assert_eq!(rig.handle.shared().dvs.decks[0].mode(), DvsMode::Relative);
        for m in DvsMode::ALL {
            assert_eq!(DvsMode::from_id(m.id()), Some(m));
        }
    }
}
