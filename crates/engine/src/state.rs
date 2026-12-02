//! Lock-free state shared between the audio thread (writer) and the UI (reader).

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

/// `f64` stored in an `AtomicU64`.
#[derive(Debug, Default)]
pub struct AtomicF64(AtomicU64);

impl AtomicF64 {
    /// New with value.
    pub const fn new(v: f64) -> Self {
        Self(AtomicU64::new(v.to_bits()))
    }
    /// Store (relaxed).
    #[inline]
    pub fn set(&self, v: f64) {
        self.0.store(v.to_bits(), Ordering::Relaxed);
    }
    /// Load (relaxed).
    #[inline]
    pub fn get(&self) -> f64 {
        f64::from_bits(self.0.load(Ordering::Relaxed))
    }
}

/// `f32` stored in an `AtomicU32`.
#[derive(Debug, Default)]
pub struct AtomicF32(AtomicU32);

impl AtomicF32 {
    /// New with value.
    pub const fn new(v: f32) -> Self {
        Self(AtomicU32::new(v.to_bits()))
    }
    /// Store (relaxed).
    #[inline]
    pub fn set(&self, v: f32) {
        self.0.store(v.to_bits(), Ordering::Relaxed);
    }
    /// Load (relaxed).
    #[inline]
    pub fn get(&self) -> f32 {
        f32::from_bits(self.0.load(Ordering::Relaxed))
    }
}

/// Per-deck state visible to the UI.
#[derive(Debug, Default)]
pub struct DeckState {
    /// Incremented every time a track is loaded or ejected.
    pub track_generation: AtomicU64,
    /// Whether a track is loaded.
    pub loaded: AtomicBool,
    /// Current audible position (frames).
    pub position: AtomicF64,
    /// Hidden slip position (frames).
    pub slip_position: AtomicF64,
    /// Track length (frames).
    pub frames: AtomicF64,
    /// Playing flag.
    pub playing: AtomicBool,
    /// Effective BPM (grid × tempo).
    pub bpm: AtomicF32,
    /// Original track BPM (0 when unknown).
    pub track_bpm: AtomicF32,
    /// Phase within beat 0..1.
    pub beat_phase: AtomicF32,
    /// Phase within bar 0..1.
    pub bar_phase: AtomicF32,
    /// Beats in a bar of the deck's grid (0 until the deck has published; read 0 as 4).
    pub beats_per_bar: AtomicU32,
    /// Tempo slider ratio.
    pub tempo: AtomicF64,
    /// Pitch shift in semitones.
    pub pitch_semitones: AtomicF32,
    /// Key lock.
    pub keylock: AtomicBool,
    /// Slip mode.
    pub slip: AtomicBool,
    /// Quantise.
    pub quantize: AtomicBool,
    /// Reverse.
    pub reverse: AtomicBool,
    /// Scratching (platter touched).
    pub scratching: AtomicBool,
    /// Is sync master.
    pub master: AtomicBool,
    /// Synced to master.
    pub synced: AtomicBool,
    /// Loop active.
    pub loop_active: AtomicBool,
    /// Loop start (frames).
    pub loop_start: AtomicF64,
    /// Loop end (frames).
    pub loop_end: AtomicF64,
    /// Main cue (frames).
    pub cue: AtomicF64,
    /// Hot cues (NaN = empty).
    pub hot_cues: [AtomicF64; crate::track::NUM_HOT_CUES],
    /// Post-FX pre-fader peak, left.
    pub peak_l: AtomicF32,
    /// Post-FX pre-fader peak, right.
    pub peak_r: AtomicF32,
    /// Headphone cue on.
    pub pfl: AtomicBool,
    /// Beat grid first beat (frames), NaN if no grid.
    pub grid_anchor: AtomicF64,
    /// Reached end of track (auto stopped).
    pub ended: AtomicBool,
    /// Slicer: slice (0..8) of the current 8-beat window under the playhead,
    /// [`NO_SLICE`] without a beat grid.
    pub slice: AtomicU32,
    /// A loop roll is held.
    pub loop_roll: AtomicBool,
    /// Key shift of the key cue mode is overriding the deck's own key shift.
    pub key_cue: AtomicBool,
    /// Stems: availability, per-stem gain, mute and solo.
    pub stems: crate::stems::StemState,
}

/// Value of [`DeckState::slice`] when there is no slice (no beat grid).
pub const NO_SLICE: u32 = u32::MAX;

impl DeckState {
    /// Fresh state.
    pub fn new() -> Self {
        let s = Self::default();
        s.tempo.set(1.0);
        s.grid_anchor.set(f64::NAN);
        s.slice.store(NO_SLICE, Ordering::Relaxed);
        for c in &s.hot_cues {
            c.set(f64::NAN);
        }
        s
    }
}

/// Per-sampler-pad state.
#[derive(Debug, Default)]
pub struct PadState {
    /// Loaded.
    pub loaded: AtomicBool,
    /// Playing.
    pub playing: AtomicBool,
    /// Progress 0..1.
    pub progress: AtomicF32,
}

/// Whole-engine shared state.
#[derive(Debug)]
pub struct SharedState {
    /// Decks.
    pub decks: Vec<DeckState>,
    /// Sampler pads.
    pub pads: Vec<PadState>,
    /// Master peak left (post limiter).
    pub master_peak_l: AtomicF32,
    /// Master peak right.
    pub master_peak_r: AtomicF32,
    /// Master clipped indicator.
    pub master_clip: AtomicBool,
    /// Limiter gain reduction dB.
    pub limiter_gr_db: AtomicF32,
    /// Callback CPU load 0..1 (processing time / buffer duration).
    pub cpu_load: AtomicF32,
    /// Count of buffers that took longer than available.
    pub xruns: AtomicU64,
    /// Recording active.
    pub recording: AtomicBool,
    /// Recorded frames so far.
    pub recorded_frames: AtomicU64,
    /// Engine sample rate.
    pub sample_rate: AtomicU32,
    /// Current callback buffer size (frames).
    pub buffer_frames: AtomicU32,
    /// Number of commands dropped because the queue was full.
    pub dropped_commands: AtomicU64,
    /// Broadcast tap active.
    pub broadcasting: AtomicBool,
    /// Master-bus samples (not frames) dropped because the broadcast ring was full.
    pub broadcast_dropped_samples: AtomicU64,
    /// DVS / audio input state.
    pub dvs: crate::dvs::DvsShared,
}

impl SharedState {
    /// Create state for `decks` decks and `pads` sampler pads.
    pub fn new(decks: usize, pads: usize, sample_rate: u32) -> Self {
        Self {
            decks: (0..decks).map(|_| DeckState::new()).collect(),
            pads: (0..pads).map(|_| PadState::default()).collect(),
            master_peak_l: AtomicF32::default(),
            master_peak_r: AtomicF32::default(),
            master_clip: AtomicBool::new(false),
            limiter_gr_db: AtomicF32::default(),
            cpu_load: AtomicF32::default(),
            xruns: AtomicU64::new(0),
            recording: AtomicBool::new(false),
            recorded_frames: AtomicU64::new(0),
            sample_rate: AtomicU32::new(sample_rate),
            buffer_frames: AtomicU32::new(0),
            dropped_commands: AtomicU64::new(0),
            broadcasting: AtomicBool::new(false),
            broadcast_dropped_samples: AtomicU64::new(0),
            dvs: crate::dvs::DvsShared::new(decks),
        }
    }
}
