//! Performance effects: echo, flanger, phaser, reverb, bit-crusher, gate, filters,
//! distortion. All tempo-aware effects sync to the deck BPM.

use crate::biquad::{Biquad, BiquadCoeffs, FilterType};
use crate::delay::DelayLine;
use crate::util::Smoother;
use std::f32::consts::PI;

/// Context passed to effects every block.
#[derive(Debug, Clone, Copy)]
pub struct FxContext {
    /// Engine sample rate in Hz.
    pub sample_rate: f32,
    /// Current deck BPM (for tempo sync). Falls back to 128 when unknown.
    pub bpm: f32,
    /// Beat phase at the start of the block in `0.0..1.0`.
    pub beat_phase: f32,
}

impl FxContext {
    /// Length of one beat in frames.
    #[inline]
    pub fn beat_frames(&self) -> f32 {
        let bpm = if self.bpm > 20.0 { self.bpm } else { 128.0 };
        self.sample_rate * 60.0 / bpm
    }
}

/// Common interface for every effect.
pub trait Effect {
    /// Human readable name.
    fn name(&self) -> &'static str;
    /// Names of the two macro parameters.
    fn param_names(&self) -> [&'static str; 2];
    /// Set macro parameter `idx` (0 or 1) in `0.0..=1.0`.
    fn set_param(&mut self, idx: usize, value: f32);
    /// Process `buf` in place (100 % wet; the slot handles dry/wet mixing).
    fn process(&mut self, buf: &mut [f32], ctx: &FxContext);
    /// Clear internal state.
    fn reset(&mut self);
}

/// Available effect algorithms.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FxKind {
    /// Tempo-synced echo with feedback.
    Echo,
    /// Classic swept short delay.
    Flanger,
    /// 4-stage all-pass phaser.
    Phaser,
    /// Schroeder/Freeverb-style reverb.
    Reverb,
    /// Sample-rate and bit-depth reduction.
    BitCrusher,
    /// Tempo-synced trance gate.
    Gate,
    /// Resonant low-pass sweep.
    LowPass,
    /// Resonant high-pass sweep.
    HighPass,
    /// Soft-clipping distortion.
    Distortion,
}

impl FxKind {
    /// All kinds in UI order.
    pub const ALL: [FxKind; 9] = [
        FxKind::Echo,
        FxKind::Flanger,
        FxKind::Phaser,
        FxKind::Reverb,
        FxKind::BitCrusher,
        FxKind::Gate,
        FxKind::LowPass,
        FxKind::HighPass,
        FxKind::Distortion,
    ];

    /// Display name.
    pub fn name(self) -> &'static str {
        match self {
            FxKind::Echo => "Echo",
            FxKind::Flanger => "Flanger",
            FxKind::Phaser => "Phaser",
            FxKind::Reverb => "Reverb",
            FxKind::BitCrusher => "BitCrusher",
            FxKind::Gate => "Gate",
            FxKind::LowPass => "LowPass",
            FxKind::HighPass => "HighPass",
            FxKind::Distortion => "Distortion",
        }
    }

    /// Index in [`FxKind::ALL`].
    pub fn index(self) -> usize {
        FxKind::ALL.iter().position(|k| *k == self).unwrap_or(0)
    }

    /// Kind from index (wraps).
    pub fn from_index(i: usize) -> FxKind {
        FxKind::ALL[i % FxKind::ALL.len()]
    }
}

// ---------------------------------------------------------------------------
// Echo
// ---------------------------------------------------------------------------

/// Tempo-synced stereo echo.
#[derive(Debug, Clone)]
pub struct Echo {
    delay: DelayLine,
    time_param: f32,
    feedback: f32,
    delay_frames: Smoother,
    tone: Biquad,
    sample_rate: f32,
}

/// Beat divisions selectable by the echo time knob.
const ECHO_DIVISIONS: [f32; 7] = [1.0 / 16.0, 1.0 / 8.0, 1.0 / 6.0, 1.0 / 4.0, 1.0 / 3.0, 1.0 / 2.0, 1.0];

impl Echo {
    /// Allocate with room for 2 s of delay.
    pub fn new(sample_rate: f32) -> Self {
        let max = (sample_rate * 2.0) as usize;
        let mut e = Self {
            delay: DelayLine::new(max),
            time_param: 0.5,
            feedback: 0.5,
            delay_frames: Smoother::new(sample_rate * 0.25, 30.0, sample_rate),
            tone: Biquad::default(),
            sample_rate,
        };
        e.tone.set_coeffs(BiquadCoeffs::compute(FilterType::LowPass, sample_rate, 6_000.0, 0.707));
        e
    }

    fn division(&self) -> f32 {
        let idx = ((self.time_param * (ECHO_DIVISIONS.len() - 1) as f32).round() as usize)
            .min(ECHO_DIVISIONS.len() - 1);
        ECHO_DIVISIONS[idx]
    }
}

impl Effect for Echo {
    fn name(&self) -> &'static str {
        "Echo"
    }
    fn param_names(&self) -> [&'static str; 2] {
        ["Time", "Feedback"]
    }
    fn set_param(&mut self, idx: usize, value: f32) {
        match idx {
            0 => self.time_param = value.clamp(0.0, 1.0),
            _ => self.feedback = value.clamp(0.0, 1.0) * 0.95,
        }
    }
    fn process(&mut self, buf: &mut [f32], ctx: &FxContext) {
        let target = (ctx.beat_frames() * self.division()).clamp(1.0, (self.delay.capacity() - 2) as f32);
        self.delay_frames.set_target(target);
        for frame in buf.as_chunks_mut::<2>().0.iter_mut() {
            let d = self.delay_frames.tick();
            let (dl, dr) = self.delay.read(d);
            let fl = self.tone.tick(0, dl) * self.feedback;
            let fr = self.tone.tick(1, dr) * self.feedback;
            self.delay.push(frame[0] + fl, frame[1] + fr);
            frame[0] = dl;
            frame[1] = dr;
        }
    }
    fn reset(&mut self) {
        self.delay.clear();
        self.tone.reset();
        self.delay_frames.reset(self.sample_rate * 0.25);
    }
}

// ---------------------------------------------------------------------------
// Flanger
// ---------------------------------------------------------------------------

/// Swept short delay with feedback.
#[derive(Debug, Clone)]
pub struct Flanger {
    delay: DelayLine,
    phase: f32,
    rate_hz: f32,
    depth: f32,
    sample_rate: f32,
}

impl Flanger {
    /// Create a flanger.
    pub fn new(sample_rate: f32) -> Self {
        Self {
            delay: DelayLine::new((sample_rate * 0.02) as usize + 4),
            phase: 0.0,
            rate_hz: 0.25,
            depth: 0.5,
            sample_rate,
        }
    }
}

impl Effect for Flanger {
    fn name(&self) -> &'static str {
        "Flanger"
    }
    fn param_names(&self) -> [&'static str; 2] {
        ["Rate", "Depth"]
    }
    fn set_param(&mut self, idx: usize, value: f32) {
        match idx {
            0 => self.rate_hz = 0.05 + value.clamp(0.0, 1.0).powi(2) * 4.0,
            _ => self.depth = value.clamp(0.0, 1.0),
        }
    }
    fn process(&mut self, buf: &mut [f32], _ctx: &FxContext) {
        let min_d = self.sample_rate * 0.0005;
        let max_d = self.sample_rate * (0.0005 + 0.009 * self.depth);
        let inc = self.rate_hz / self.sample_rate;
        let fb = 0.35 + 0.4 * self.depth;
        for frame in buf.as_chunks_mut::<2>().0.iter_mut() {
            let lfo = 0.5 - 0.5 * (2.0 * PI * self.phase).cos();
            self.phase += inc;
            if self.phase >= 1.0 {
                self.phase -= 1.0;
            }
            let d = min_d + (max_d - min_d) * lfo;
            let (dl, dr) = self.delay.read(d);
            self.delay.push(frame[0] + dl * fb, frame[1] + dr * fb);
            frame[0] = 0.5 * (frame[0] + dl);
            frame[1] = 0.5 * (frame[1] + dr);
        }
    }
    fn reset(&mut self) {
        self.delay.clear();
        self.phase = 0.0;
    }
}

// ---------------------------------------------------------------------------
// Phaser
// ---------------------------------------------------------------------------

/// 4-stage all-pass phaser with feedback.
#[derive(Debug, Clone)]
pub struct Phaser {
    stages: [Biquad; 4],
    phase: f32,
    rate_hz: f32,
    depth: f32,
    feedback: [f32; 2],
    sample_rate: f32,
}

impl Phaser {
    /// Create a phaser.
    pub fn new(sample_rate: f32) -> Self {
        Self {
            stages: [Biquad::default(); 4],
            phase: 0.0,
            rate_hz: 0.3,
            depth: 0.6,
            feedback: [0.0; 2],
            sample_rate,
        }
    }
}

impl Effect for Phaser {
    fn name(&self) -> &'static str {
        "Phaser"
    }
    fn param_names(&self) -> [&'static str; 2] {
        ["Rate", "Depth"]
    }
    fn set_param(&mut self, idx: usize, value: f32) {
        match idx {
            0 => self.rate_hz = 0.05 + value.clamp(0.0, 1.0).powi(2) * 6.0,
            _ => self.depth = value.clamp(0.0, 1.0),
        }
    }
    fn process(&mut self, buf: &mut [f32], _ctx: &FxContext) {
        let inc = self.rate_hz / self.sample_rate;
        // Update coefficients once per 32 frames to save CPU.
        for block in buf.chunks_mut(64) {
            let lfo = 0.5 - 0.5 * (2.0 * PI * self.phase).cos();
            self.phase += inc * (block.len() / 2) as f32;
            if self.phase >= 1.0 {
                self.phase -= 1.0;
            }
            let center = 300.0 * (20.0_f32).powf(lfo * self.depth); // 300 Hz .. 6 kHz
            for (i, st) in self.stages.iter_mut().enumerate() {
                let f = center * (1.0 + 0.7 * i as f32);
                st.set_coeffs(BiquadCoeffs::compute(FilterType::AllPass, self.sample_rate, f, 0.6));
            }
            let fb = 0.5 * self.depth;
            for frame in block.as_chunks_mut::<2>().0.iter_mut() {
                for ch in 0..2 {
                    let mut s = frame[ch] + self.feedback[ch] * fb;
                    for st in self.stages.iter_mut() {
                        s = st.tick(ch, s);
                    }
                    self.feedback[ch] = s;
                    frame[ch] = 0.5 * (frame[ch] + s);
                }
            }
        }
    }
    fn reset(&mut self) {
        self.stages.iter_mut().for_each(|s| s.reset());
        self.feedback = [0.0; 2];
        self.phase = 0.0;
    }
}

// ---------------------------------------------------------------------------
// Reverb (Freeverb topology)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct Comb {
    buf: Vec<f32>,
    idx: usize,
    filter_store: f32,
}

impl Comb {
    fn new(len: usize) -> Self {
        Self { buf: vec![0.0; len.max(1)], idx: 0, filter_store: 0.0 }
    }
    #[inline]
    fn tick(&mut self, input: f32, feedback: f32, damp: f32) -> f32 {
        let out = self.buf[self.idx];
        self.filter_store = out * (1.0 - damp) + self.filter_store * damp;
        self.buf[self.idx] = input + self.filter_store * feedback;
        self.idx += 1;
        if self.idx >= self.buf.len() {
            self.idx = 0;
        }
        out
    }
    fn clear(&mut self) {
        self.buf.iter_mut().for_each(|s| *s = 0.0);
        self.filter_store = 0.0;
    }
}

#[derive(Debug, Clone)]
struct AllPass {
    buf: Vec<f32>,
    idx: usize,
}

impl AllPass {
    fn new(len: usize) -> Self {
        Self { buf: vec![0.0; len.max(1)], idx: 0 }
    }
    #[inline]
    fn tick(&mut self, input: f32) -> f32 {
        let bufout = self.buf[self.idx];
        let out = -input + bufout;
        self.buf[self.idx] = input + bufout * 0.5;
        self.idx += 1;
        if self.idx >= self.buf.len() {
            self.idx = 0;
        }
        out
    }
    fn clear(&mut self) {
        self.buf.iter_mut().for_each(|s| *s = 0.0);
    }
}

/// Freeverb-style stereo reverb.
#[derive(Debug, Clone)]
pub struct Reverb {
    combs: [[Comb; 8]; 2],
    allpasses: [[AllPass; 4]; 2],
    room: f32,
    damp: f32,
}

const COMB_TUNING: [usize; 8] = [1116, 1188, 1277, 1356, 1422, 1491, 1557, 1617];
const ALLPASS_TUNING: [usize; 4] = [556, 441, 341, 225];
const STEREO_SPREAD: usize = 23;

impl Reverb {
    /// Create a reverb (tunings are scaled from the 44.1 kHz reference).
    pub fn new(sample_rate: f32) -> Self {
        let scale = sample_rate / 44_100.0;
        let mk_comb = |spread: usize| -> [Comb; 8] {
            std::array::from_fn(|i| Comb::new(((COMB_TUNING[i] + spread) as f32 * scale) as usize))
        };
        let mk_ap = |spread: usize| -> [AllPass; 4] {
            std::array::from_fn(|i| AllPass::new(((ALLPASS_TUNING[i] + spread) as f32 * scale) as usize))
        };
        Self {
            combs: [mk_comb(0), mk_comb(STEREO_SPREAD)],
            allpasses: [mk_ap(0), mk_ap(STEREO_SPREAD)],
            room: 0.7,
            damp: 0.4,
        }
    }
}

impl Effect for Reverb {
    fn name(&self) -> &'static str {
        "Reverb"
    }
    fn param_names(&self) -> [&'static str; 2] {
        ["Size", "Damping"]
    }
    fn set_param(&mut self, idx: usize, value: f32) {
        match idx {
            0 => self.room = 0.5 + value.clamp(0.0, 1.0) * 0.48,
            _ => self.damp = value.clamp(0.0, 1.0) * 0.9,
        }
    }
    fn process(&mut self, buf: &mut [f32], _ctx: &FxContext) {
        for frame in buf.as_chunks_mut::<2>().0.iter_mut() {
            let input = (frame[0] + frame[1]) * 0.015;
            for ch in 0..2 {
                let mut acc = 0.0;
                for c in self.combs[ch].iter_mut() {
                    acc += c.tick(input, self.room, self.damp);
                }
                for a in self.allpasses[ch].iter_mut() {
                    acc = a.tick(acc);
                }
                frame[ch] = acc * 3.0;
            }
        }
    }
    fn reset(&mut self) {
        for ch in 0..2 {
            self.combs[ch].iter_mut().for_each(|c| c.clear());
            self.allpasses[ch].iter_mut().for_each(|a| a.clear());
        }
    }
}

// ---------------------------------------------------------------------------
// BitCrusher
// ---------------------------------------------------------------------------

/// Sample-rate reduction and quantisation.
#[derive(Debug, Clone)]
pub struct BitCrusher {
    downsample: f32,
    bits: f32,
    counter: f32,
    held: [f32; 2],
}

impl BitCrusher {
    /// Create a bit crusher.
    pub fn new() -> Self {
        Self { downsample: 1.0, bits: 16.0, counter: 0.0, held: [0.0; 2] }
    }
}

impl Default for BitCrusher {
    fn default() -> Self {
        Self::new()
    }
}

impl Effect for BitCrusher {
    fn name(&self) -> &'static str {
        "BitCrusher"
    }
    fn param_names(&self) -> [&'static str; 2] {
        ["Rate", "Bits"]
    }
    fn set_param(&mut self, idx: usize, value: f32) {
        match idx {
            0 => self.downsample = 1.0 + value.clamp(0.0, 1.0) * 39.0,
            _ => self.bits = 16.0 - value.clamp(0.0, 1.0) * 13.0,
        }
    }
    fn process(&mut self, buf: &mut [f32], _ctx: &FxContext) {
        let levels = 2.0_f32.powf(self.bits);
        for frame in buf.as_chunks_mut::<2>().0.iter_mut() {
            self.counter += 1.0;
            if self.counter >= self.downsample {
                self.counter -= self.downsample;
                for ch in 0..2 {
                    self.held[ch] = (frame[ch] * levels).round() / levels;
                }
            }
            frame[0] = self.held[0];
            frame[1] = self.held[1];
        }
    }
    fn reset(&mut self) {
        self.counter = 0.0;
        self.held = [0.0; 2];
    }
}

// ---------------------------------------------------------------------------
// Gate
// ---------------------------------------------------------------------------

/// Tempo-synced trance gate.
#[derive(Debug, Clone)]
pub struct Gate {
    division_param: f32,
    duty: f32,
    gain: Smoother,
    frames_into_block: f64,
}

const GATE_DIVISIONS: [f32; 6] = [1.0 / 16.0, 1.0 / 8.0, 1.0 / 6.0, 1.0 / 4.0, 1.0 / 3.0, 1.0 / 2.0];

impl Gate {
    /// Create a gate.
    pub fn new(sample_rate: f32) -> Self {
        Self {
            division_param: 0.5,
            duty: 0.5,
            gain: Smoother::new(1.0, 2.0, sample_rate),
            frames_into_block: 0.0,
        }
    }
}

impl Effect for Gate {
    fn name(&self) -> &'static str {
        "Gate"
    }
    fn param_names(&self) -> [&'static str; 2] {
        ["Rate", "Duty"]
    }
    fn set_param(&mut self, idx: usize, value: f32) {
        match idx {
            0 => self.division_param = value.clamp(0.0, 1.0),
            _ => self.duty = 0.1 + value.clamp(0.0, 1.0) * 0.8,
        }
    }
    fn process(&mut self, buf: &mut [f32], ctx: &FxContext) {
        let idx = ((self.division_param * (GATE_DIVISIONS.len() - 1) as f32).round() as usize)
            .min(GATE_DIVISIONS.len() - 1);
        let period = (ctx.beat_frames() * GATE_DIVISIONS[idx]).max(32.0) as f64;
        // Lock phase to the beat grid.
        let mut phase = (ctx.beat_phase as f64 * ctx.beat_frames() as f64) % period;
        for frame in buf.as_chunks_mut::<2>().0.iter_mut() {
            let open = (phase / period) < self.duty as f64;
            self.gain.set_target(if open { 1.0 } else { 0.0 });
            let g = self.gain.tick();
            frame[0] *= g;
            frame[1] *= g;
            phase += 1.0;
            if phase >= period {
                phase -= period;
            }
        }
        self.frames_into_block = phase;
    }
    fn reset(&mut self) {
        self.gain.reset(1.0);
    }
}

// ---------------------------------------------------------------------------
// Sweep filters
// ---------------------------------------------------------------------------

/// Resonant sweepable filter effect (low- or high-pass).
#[derive(Debug, Clone)]
pub struct SweepFilter {
    kind: FilterType,
    stage1: Biquad,
    stage2: Biquad,
    cutoff_param: f32,
    resonance: f32,
    sample_rate: f32,
}

impl SweepFilter {
    /// Create a low-pass sweep.
    pub fn lowpass(sample_rate: f32) -> Self {
        let mut f = Self {
            kind: FilterType::LowPass,
            stage1: Biquad::default(),
            stage2: Biquad::default(),
            cutoff_param: 0.5,
            resonance: 1.0,
            sample_rate,
        };
        f.update();
        f
    }
    /// Create a high-pass sweep.
    pub fn highpass(sample_rate: f32) -> Self {
        let mut f = Self::lowpass(sample_rate);
        f.kind = FilterType::HighPass;
        f.update();
        f
    }
    fn update(&mut self) {
        let f = 40.0 * (16_000.0 / 40.0_f32).powf(self.cutoff_param);
        self.stage1.set_coeffs(BiquadCoeffs::compute(self.kind, self.sample_rate, f, 0.707));
        self.stage2.set_coeffs(BiquadCoeffs::compute(self.kind, self.sample_rate, f, self.resonance));
    }
}

impl Effect for SweepFilter {
    fn name(&self) -> &'static str {
        match self.kind {
            FilterType::HighPass => "HighPass",
            _ => "LowPass",
        }
    }
    fn param_names(&self) -> [&'static str; 2] {
        ["Cutoff", "Resonance"]
    }
    fn set_param(&mut self, idx: usize, value: f32) {
        match idx {
            0 => self.cutoff_param = value.clamp(0.0, 1.0),
            _ => self.resonance = 0.5 + value.clamp(0.0, 1.0) * 4.0,
        }
        self.update();
    }
    fn process(&mut self, buf: &mut [f32], _ctx: &FxContext) {
        for frame in buf.as_chunks_mut::<2>().0.iter_mut() {
            for ch in 0..2 {
                let s = self.stage1.tick(ch, frame[ch]);
                frame[ch] = self.stage2.tick(ch, s);
            }
        }
    }
    fn reset(&mut self) {
        self.stage1.reset();
        self.stage2.reset();
    }
}

// ---------------------------------------------------------------------------
// Distortion
// ---------------------------------------------------------------------------

/// Soft-clip waveshaper with tone control.
#[derive(Debug, Clone)]
pub struct Distortion {
    drive: f32,
    tone: Biquad,
    sample_rate: f32,
}

impl Distortion {
    /// Create a distortion.
    pub fn new(sample_rate: f32) -> Self {
        let mut d = Self { drive: 2.0, tone: Biquad::default(), sample_rate };
        d.set_param(1, 0.5);
        d
    }
}

impl Effect for Distortion {
    fn name(&self) -> &'static str {
        "Distortion"
    }
    fn param_names(&self) -> [&'static str; 2] {
        ["Drive", "Tone"]
    }
    fn set_param(&mut self, idx: usize, value: f32) {
        match idx {
            0 => self.drive = 1.0 + value.clamp(0.0, 1.0) * 24.0,
            _ => {
                let f = 1_000.0 * (16.0_f32).powf(value.clamp(0.0, 1.0));
                self.tone.set_coeffs(BiquadCoeffs::compute(FilterType::LowPass, self.sample_rate, f, 0.707));
            }
        }
    }
    fn process(&mut self, buf: &mut [f32], _ctx: &FxContext) {
        let norm = 1.0 / (self.drive.min(4.0)).tanh();
        for frame in buf.as_chunks_mut::<2>().0.iter_mut() {
            for ch in 0..2 {
                let s = (frame[ch] * self.drive).tanh() * norm * 0.8;
                frame[ch] = self.tone.tick(ch, s);
            }
        }
    }
    fn reset(&mut self) {
        self.tone.reset();
    }
}

// ---------------------------------------------------------------------------
// Slot
// ---------------------------------------------------------------------------

/// One effect slot. All algorithms are pre-allocated so switching the active
/// effect on the audio thread never allocates.
#[derive(Debug, Clone)]
pub struct FxSlot {
    kind: FxKind,
    enabled: bool,
    mix: Smoother,
    params: [f32; 2],
    echo: Echo,
    flanger: Flanger,
    phaser: Phaser,
    reverb: Reverb,
    crusher: BitCrusher,
    gate: Gate,
    lowpass: SweepFilter,
    highpass: SweepFilter,
    distortion: Distortion,
    scratch: Vec<f32>,
}

impl FxSlot {
    /// Create a slot able to process blocks up to `max_block_frames`.
    pub fn new(sample_rate: f32, max_block_frames: usize) -> Self {
        let mut s = Self {
            kind: FxKind::Echo,
            enabled: false,
            mix: Smoother::new(0.5, 10.0, sample_rate),
            params: [0.5, 0.5],
            echo: Echo::new(sample_rate),
            flanger: Flanger::new(sample_rate),
            phaser: Phaser::new(sample_rate),
            reverb: Reverb::new(sample_rate),
            crusher: BitCrusher::new(),
            gate: Gate::new(sample_rate),
            lowpass: SweepFilter::lowpass(sample_rate),
            highpass: SweepFilter::highpass(sample_rate),
            distortion: Distortion::new(sample_rate),
            scratch: vec![0.0; max_block_frames * 2],
        };
        s.apply_params();
        s
    }

    /// Currently selected algorithm.
    pub fn kind(&self) -> FxKind {
        self.kind
    }

    /// Whether the slot is active.
    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// Current macro parameters.
    pub fn params(&self) -> [f32; 2] {
        self.params
    }

    /// Dry/wet target.
    pub fn mix(&self) -> f32 {
        self.mix.target()
    }

    /// Select the algorithm. State of the new algorithm is reset.
    pub fn set_kind(&mut self, kind: FxKind) {
        if kind != self.kind {
            self.kind = kind;
            self.current_mut().reset();
            self.apply_params();
        }
    }

    /// Enable / disable. Disabling resets the effect so tails don't linger.
    pub fn set_enabled(&mut self, on: bool) {
        if self.enabled && !on {
            self.current_mut().reset();
        }
        self.enabled = on;
    }

    /// Set dry/wet in `0.0..=1.0`.
    pub fn set_mix(&mut self, mix: f32) {
        self.mix.set_target(mix.clamp(0.0, 1.0));
    }

    /// Set macro parameter `idx` in `0.0..=1.0`.
    pub fn set_param(&mut self, idx: usize, value: f32) {
        let idx = idx.min(1);
        self.params[idx] = value.clamp(0.0, 1.0);
        let v = self.params[idx];
        self.current_mut().set_param(idx, v);
    }

    /// Parameter names for the active effect.
    pub fn param_names(&self) -> [&'static str; 2] {
        self.current().param_names()
    }

    fn apply_params(&mut self) {
        let p = self.params;
        let fx = self.current_mut();
        fx.set_param(0, p[0]);
        fx.set_param(1, p[1]);
    }

    fn current(&self) -> &dyn Effect {
        match self.kind {
            FxKind::Echo => &self.echo,
            FxKind::Flanger => &self.flanger,
            FxKind::Phaser => &self.phaser,
            FxKind::Reverb => &self.reverb,
            FxKind::BitCrusher => &self.crusher,
            FxKind::Gate => &self.gate,
            FxKind::LowPass => &self.lowpass,
            FxKind::HighPass => &self.highpass,
            FxKind::Distortion => &self.distortion,
        }
    }

    fn current_mut(&mut self) -> &mut dyn Effect {
        match self.kind {
            FxKind::Echo => &mut self.echo,
            FxKind::Flanger => &mut self.flanger,
            FxKind::Phaser => &mut self.phaser,
            FxKind::Reverb => &mut self.reverb,
            FxKind::BitCrusher => &mut self.crusher,
            FxKind::Gate => &mut self.gate,
            FxKind::LowPass => &mut self.lowpass,
            FxKind::HighPass => &mut self.highpass,
            FxKind::Distortion => &mut self.distortion,
        }
    }

    /// Process a block in place with dry/wet mixing. Blocks larger than the
    /// configured maximum are processed in chunks.
    pub fn process(&mut self, buf: &mut [f32], ctx: &FxContext) {
        if !self.enabled {
            return;
        }
        let cap = self.scratch.len();
        let mut offset = 0;
        let mut local = *ctx;
        while offset < buf.len() {
            let n = (buf.len() - offset).min(cap);
            let chunk = &mut buf[offset..offset + n];
            self.scratch[..n].copy_from_slice(chunk);
            {
                let wet = &mut self.scratch[..n];
                match self.kind {
                    FxKind::Echo => self.echo.process(wet, &local),
                    FxKind::Flanger => self.flanger.process(wet, &local),
                    FxKind::Phaser => self.phaser.process(wet, &local),
                    FxKind::Reverb => self.reverb.process(wet, &local),
                    FxKind::BitCrusher => self.crusher.process(wet, &local),
                    FxKind::Gate => self.gate.process(wet, &local),
                    FxKind::LowPass => self.lowpass.process(wet, &local),
                    FxKind::HighPass => self.highpass.process(wet, &local),
                    FxKind::Distortion => self.distortion.process(wet, &local),
                }
            }
            // Keep tempo-synced effects phase-coherent across sub-chunks.
            local.beat_phase = (local.beat_phase + (n / 2) as f32 / local.beat_frames()).fract();
            let mix = self.mix.advance(n / 2);
            // Filters, gate and crusher are "insert" effects: full replacement at mix=1.
            for (d, w) in chunk.iter_mut().zip(self.scratch[..n].iter()) {
                *d = *d * (1.0 - mix) + *w * mix;
            }
            offset += n;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> FxContext {
        FxContext { sample_rate: 48_000.0, bpm: 120.0, beat_phase: 0.0 }
    }

    fn impulse(n: usize) -> Vec<f32> {
        let mut v = vec![0.0; n * 2];
        v[0] = 1.0;
        v[1] = 1.0;
        v
    }

    #[test]
    fn echo_repeats_at_beat_division() {
        let mut slot = FxSlot::new(48_000.0, 4096);
        slot.set_kind(FxKind::Echo);
        slot.set_enabled(true);
        slot.set_mix(1.0);
        slot.set_param(0, 1.0); // 1 beat = 24_000 frames at 120 BPM
        slot.set_param(1, 0.5);
        let mut buf = impulse(48_000);
        slot.process(&mut buf, &ctx());
        // Find the first echo peak (ignore the first few frames where the smoother settles).
        let (idx, _) = buf
            .as_chunks::<2>()
            .0
            .iter()
            .enumerate()
            .skip(1000)
            .max_by(|a, b| a.1[0].abs().partial_cmp(&b.1[0].abs()).unwrap())
            .unwrap();
        assert!((idx as i64 - 24_000).abs() < 50, "echo at {idx}");
    }

    #[test]
    fn disabled_slot_is_transparent() {
        let mut slot = FxSlot::new(48_000.0, 256);
        let orig = impulse(512);
        let mut buf = orig.clone();
        slot.process(&mut buf, &ctx());
        assert_eq!(buf, orig);
    }

    #[test]
    fn all_effects_run_without_nan() {
        for kind in FxKind::ALL {
            let mut slot = FxSlot::new(48_000.0, 256);
            slot.set_kind(kind);
            slot.set_enabled(true);
            slot.set_mix(1.0);
            let mut buf: Vec<f32> = (0..4096).map(|i| ((i as f32) * 0.07).sin() * 0.5).collect();
            slot.process(&mut buf, &ctx());
            assert!(buf.iter().all(|s| s.is_finite()), "{kind:?} produced NaN");
            assert!(buf.iter().all(|s| s.abs() < 4.0), "{kind:?} blew up");
        }
    }

    #[test]
    fn gate_silences_part_of_beat() {
        let mut slot = FxSlot::new(48_000.0, 4096);
        slot.set_kind(FxKind::Gate);
        slot.set_enabled(true);
        slot.set_mix(1.0);
        slot.set_param(0, 1.0); // 1/2 beat = 12_000 frames
        slot.set_param(1, 0.5); // 50 % duty
        let mut buf = vec![1.0f32; 24_000 * 2];
        slot.process(&mut buf, &ctx());
        let open = buf[200 * 2];
        let closed = buf[9_000 * 2];
        assert!(open > 0.9 && closed < 0.1, "open {open} closed {closed}");
    }
}
