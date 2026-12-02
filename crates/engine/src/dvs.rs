//! DVS (digital vinyl system): sound-card input → timecode decoding → deck control.
//!
//! ```text
//!  input callback (cpal)          audio callback (Engine::process)
//!  ─────────────────────          ─────────────────────────────────
//!  InputFeeder ──4-ch frames──▶ rtrb ──▶ Dvs::begin_block
//!                                         ├─ drift / xrun control (target fill level)
//!                                         ├─ inputs 1/2, 3/4 → per-deck TimecodeDecoder
//!                                         ├─ Relative: deck.set_external_rate(speed)
//!                                         └─ Through:  deck.process_through(input)
//! ```
//!
//! The ring always carries four channels per frame (inputs 1–4; missing device
//! channels are zero). Input and output run on different clocks, so the
//! consumer keeps the ring around a target fill level by occasionally dropping
//! or repeating one frame, flushes a hopelessly over-filled ring and holds the
//! last frame on underflow. A timecode carrier tolerates this.
//!
//! The ring exists for the whole engine lifetime; the producer end is parked in
//! [`DvsInputPort`] and lent to an input stream as an [`InputFeeder`], which
//! returns it when dropped. Without an input stream the decks simply see "no signal".

use crate::deck::Deck;
use crate::state::{AtomicF32, SharedState};
use djcraft_dsp::timecode::{TimecodeConfig, TimecodeDecoder};
use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::Arc;

/// Channels per frame in the input ring (inputs 1–4).
pub const INPUT_CHANNELS: usize = 4;
/// Stereo input pairs (1/2 and 3/4).
pub const INPUT_PAIRS: usize = INPUT_CHANNELS / 2;
/// Ring capacity in frames (≈ 340 ms at 48 kHz).
pub const INPUT_RING_FRAMES: usize = 16_384;
/// Points kept per deck for the X/Y signal scope.
pub const SCOPE_POINTS: usize = 128;
/// Length of the platter-stop ramp after the timecode signal disappears.
pub const SIGNAL_LOSS_RAMP_SECS: f64 = 0.15;
/// Fill-level dead band (frames) before drift correction kicks in.
const DRIFT_SLACK: f64 = 24.0;
/// How long the ring may stay empty before the input counts as stopped.
const STARVE_SECS: f64 = 0.2;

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
}

impl DvsMode {
    /// Next mode in the Off → Relative → Through cycle.
    pub fn next(self) -> DvsMode {
        match self {
            DvsMode::Off => DvsMode::Relative,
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
        }
    }

    fn to_u8(self) -> u8 {
        match self {
            DvsMode::Off => 0,
            DvsMode::Relative => 1,
            DvsMode::Through => 2,
        }
    }

    fn from_u8(v: u8) -> DvsMode {
        match v {
            1 => DvsMode::Relative,
            2 => DvsMode::Through,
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
    /// Off by default: the record has full control.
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
        }
    }

    /// Current mode.
    pub fn mode(&self) -> DvsMode {
        DvsMode::from_u8(self.mode.load(Ordering::Relaxed))
    }
}

/// DVS / audio-input state shared with the UI.
#[derive(Debug)]
pub struct DvsShared {
    /// Per-deck state.
    pub decks: Vec<DvsDeckShared>,
    /// Input samples are arriving.
    pub input_active: AtomicBool,
    /// Under-/overflows detected by the engine (consumer side).
    pub input_xruns: AtomicU64,
    /// Blocks dropped by the input callback because the ring was full.
    pub input_overflows: AtomicU64,
    /// Current ring fill level in frames.
    pub input_fill: AtomicU32,
    /// Frames per input callback (written by the input stream).
    pub input_block: AtomicU32,
}

impl DvsShared {
    /// State for `decks` decks.
    pub fn new(decks: usize) -> Self {
        Self {
            decks: (0..decks).map(|_| DvsDeckShared::new()).collect(),
            input_active: AtomicBool::new(false),
            input_xruns: AtomicU64::new(0),
            input_overflows: AtomicU64::new(0),
            input_fill: AtomicU32::new(0),
            input_block: AtomicU32::new(0),
        }
    }

    /// All input xruns (both sides).
    pub fn total_xruns(&self) -> u64 {
        self.input_xruns.load(Ordering::Relaxed) + self.input_overflows.load(Ordering::Relaxed)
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
}

/// Engine-side DVS processor (lives on the audio thread).
pub struct Dvs {
    sample_rate: u32,
    rx: rtrb::Consumer<f32>,
    shared: Arc<SharedState>,
    raw: Vec<f32>,
    pairs: Vec<Vec<f32>>,
    silence: Vec<f32>,
    last: [f32; INPUT_CHANNELS],
    active: bool,
    starved: usize,
    fill_avg: f64,
    fill: usize,
    xruns: u64,
    ramp_frames: usize,
    decks: Vec<DeckDvs>,
}

impl Dvs {
    /// Create the DVS processor and the UI-side input port.
    pub fn new(
        sample_rate: u32,
        max_block: usize,
        decks: usize,
        shared: Arc<SharedState>,
    ) -> (Dvs, DvsInputPort) {
        let (tx, rx) = rtrb::RingBuffer::<f32>::new(INPUT_RING_FRAMES * INPUT_CHANNELS);
        let port = DvsInputPort { slot: Arc::new(Mutex::new(Some(tx))), shared: shared.clone() };
        let dvs = Dvs {
            sample_rate,
            rx,
            shared,
            raw: vec![0.0; (max_block + 1) * INPUT_CHANNELS],
            pairs: (0..INPUT_PAIRS).map(|_| vec![0.0; max_block * 2]).collect(),
            silence: vec![0.0; max_block * 2],
            last: [0.0; INPUT_CHANNELS],
            active: false,
            starved: 0,
            fill_avg: 0.0,
            fill: 0,
            xruns: 0,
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
        match mode {
            DvsMode::Relative => {
                // Start from the current signal without a ramp.
                dd.had_signal = dd.decoder.signal();
                k.set_external_rate(Some(dd.decoder.speed()), dd.cfg.software_pitch);
            }
            DvsMode::Off | DvsMode::Through => k.set_external_rate(None, false),
        }
    }

    /// Cycle a deck's mode.
    pub fn cycle_mode(&mut self, deck: usize, decks: &mut [Deck]) {
        let next = self.mode(deck).next();
        self.set_mode(deck, next, decks);
    }

    /// Update a deck's settings.
    pub fn set_config(&mut self, deck: usize, cfg: DvsDeckConfig) {
        if let Some(dd) = self.decks.get_mut(deck) {
            if dd.cfg.input_pair != cfg.input_pair {
                dd.decoder.reset();
            }
            dd.cfg = cfg;
            dd.decoder.set_config(cfg.timecode);
        }
    }

    fn target_fill(&self, n: usize) -> usize {
        let block = self.shared.dvs.input_block.load(Ordering::Relaxed) as usize;
        (block.max(64) + n).min(INPUT_RING_FRAMES / 2)
    }

    /// Read `frames` frames from the ring into `raw[at..]`.
    fn read_frames(&mut self, at: usize, frames: usize) -> usize {
        let want = frames * INPUT_CHANNELS;
        let Ok(chunk) = self.rx.read_chunk(want) else {
            return 0;
        };
        let (a, b) = chunk.as_slices();
        let start = at * INPUT_CHANNELS;
        let dst = &mut self.raw[start..start + want];
        dst[..a.len()].copy_from_slice(a);
        dst[a.len()..].copy_from_slice(b);
        chunk.commit_all();
        if frames > 0 {
            let s = (at + frames - 1) * INPUT_CHANNELS;
            self.last.copy_from_slice(&self.raw[s..s + INPUT_CHANNELS]);
        }
        frames
    }

    fn skip_frames(&mut self, frames: usize) {
        if let Ok(chunk) = self.rx.read_chunk(frames * INPUT_CHANNELS) {
            chunk.commit_all();
        }
    }

    fn hold_from(&mut self, from: usize, to: usize) {
        for f in from..to {
            let s = f * INPUT_CHANNELS;
            self.raw[s..s + INPUT_CHANNELS].copy_from_slice(&self.last);
        }
    }

    /// Pull `n` frames of input into `raw`, keeping the ring near its target fill.
    fn pull(&mut self, n: usize) {
        let mut avail = self.rx.slots() / INPUT_CHANNELS;
        let target = self.target_fill(n);
        if !self.active {
            // Wait until enough has been buffered to ride out callback jitter.
            if avail >= target + n {
                self.active = true;
                self.starved = 0;
                // Start at the target fill level.
                self.skip_frames(avail - target);
                avail = target;
                self.fill_avg = avail as f64;
            } else {
                self.raw[..n * INPUT_CHANNELS].iter_mut().for_each(|s| *s = 0.0);
                self.fill = avail;
                return;
            }
        }

        // Badly over-filled (input clock much faster, or the output stalled): flush.
        let block = self.shared.dvs.input_block.load(Ordering::Relaxed) as usize;
        if avail > target + 2 * n.max(block) + 512 {
            self.skip_frames(avail - target);
            avail = target;
            self.fill_avg = target as f64;
            self.xruns += 1;
        }
        self.fill_avg += 0.02 * (avail as f64 - self.fill_avg);
        let mut take = n;
        if self.fill_avg > target as f64 + DRIFT_SLACK && avail > n {
            take = n + 1; // drop one frame
            self.fill_avg -= 1.0;
        } else if self.fill_avg < target as f64 - DRIFT_SLACK && n > 1 {
            take = n - 1; // repeat one frame
            self.fill_avg += 1.0;
        }

        if avail < take {
            // Underflow: use what is there, hold the last frame for the rest.
            if avail == 0 {
                if self.starved == 0 {
                    self.xruns += 1;
                }
                self.starved += n;
                if self.starved as f64 > STARVE_SECS * self.sample_rate as f64 {
                    self.active = false; // input stopped; no more xrun counting
                }
            } else {
                self.xruns += 1;
                self.starved = 0;
            }
            let got = self.read_frames(0, avail);
            self.hold_from(got, n);
            self.fill_avg = target as f64;
        } else {
            self.starved = 0;
            let got = self.read_frames(0, take);
            if got < n {
                self.hold_from(got, n);
            }
            // With take == n + 1 the extra frame simply stays unused.
        }
        self.fill = self.rx.slots() / INPUT_CHANNELS;
    }

    /// Run before the decks render a block: read the input, decode timecode and
    /// set each Relative deck's external rate.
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
        let ramp_frames = self.ramp_frames;
        for (i, dd) in self.decks.iter_mut().enumerate() {
            let input = match dd.cfg.input_pair {
                Some(p) if self.active => self.pairs.get(p as usize).map(|b| &b[..n * 2]),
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
            if dd.mode != DvsMode::Relative {
                continue;
            }
            let signal = dd.decoder.signal();
            if signal {
                dd.rate = dd.decoder.speed();
                dd.had_signal = true;
                dd.ramp_left = 0;
            } else {
                if dd.had_signal {
                    // Signal lost: spin down like a platter instead of clicking to a stop.
                    dd.had_signal = false;
                    dd.ramp_from = dd.decoder.last_good_speed();
                    dd.ramp_left = ramp_frames;
                }
                dd.ramp_left = dd.ramp_left.saturating_sub(n);
                dd.rate = dd.ramp_from * dd.ramp_left as f64 / ramp_frames as f64;
            }
            if let Some(k) = decks.get_mut(i) {
                k.set_external_rate(Some(dd.rate), dd.cfg.software_pitch);
            }
        }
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
            Some(p) if self.active => self.pairs.get(p as usize).map(|b| &b[..n]),
            _ => None,
        };
        k.process_through(input.unwrap_or(&self.silence[..n]), out);
        true
    }

    /// Publish state for the UI.
    pub fn publish(&self, st: &DvsShared) {
        st.input_active.store(self.active, Ordering::Relaxed);
        st.input_xruns.store(self.xruns, Ordering::Relaxed);
        st.input_fill.store(self.fill.min(u32::MAX as usize) as u32, Ordering::Relaxed);
        for (dd, s) in self.decks.iter().zip(st.decks.iter()) {
            s.mode.store(dd.mode.to_u8(), Ordering::Relaxed);
            if !dd.decoded {
                s.signal.store(false, Ordering::Relaxed);
                s.speed.set(0.0);
                s.level_db.set(-120.0);
                s.quality.set(0.0);
                continue;
            }
            s.signal.store(dd.decoder.signal(), Ordering::Relaxed);
            s.speed.set(dd.decoder.speed() as f32);
            s.level_db.set(dd.decoder.level_db());
            s.quality.set(dd.decoder.quality());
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
    }

    impl Rig {
        fn new() -> Rig {
            let (engine, handle) = Engine::new(SR);
            let feeder = handle.dvs_input().take_feeder().unwrap();
            assert!(handle.dvs_input().take_feeder().is_none(), "producer is exclusive");
            let gen = TimecodeGenerator::for_config(&TimecodeConfig::default(), SR);
            let rig =
                Rig { engine, handle, feeder, gen, out: vec![0.0; BLOCK * 2], input: vec![0.0; BLOCK * 2] };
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
        // A stalled input (one missing block) is an xrun, not a crash; decoding recovers.
        rig.engine.process(&mut rig.out, 2);
        rig.engine.process(&mut rig.out, 2);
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
}
