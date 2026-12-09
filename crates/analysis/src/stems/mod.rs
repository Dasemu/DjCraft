//! Stem separation: split a stereo mix into vocals, drums, bass and other.
//!
//! [`StemSeparator`] is the backend interface. A backend reads decoded interleaved
//! stereo audio and streams four stems, in order and in finished chunks, into a
//! [`StemSink`]. Streaming keeps memory bounded: a backend holds only the blocks it
//! is working on, and the sink decides what to keep (a compact [`Stems`] for
//! playback, four WAV files for the command line, or full `f32` buffers in tests).
//!
//! The invariant every backend keeps: the four stems sum back to the input (within
//! float rounding). DjCraft relies on it: with every stem at unity gain a deck
//! plays the original, and [`Stems`] stores only three stems and derives "other"
//! as `mix - vocals - drums - bass`.
//!
//! The shipped backend, [`dsp::DspSeparator`], is a signal-processing
//! approximation (median-filter harmonic/percussive separation, a low-band split
//! and stereo/stability cues for the voice, combined with Wiener-style soft masks).
//! It does not match a trained neural separator; see `docs/STEMS.md`.

pub mod cache;
pub mod dsp;

#[cfg(test)]
mod tests;

use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// One of the four stems.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Stem {
    /// Lead and backing vocals (anything voice-like).
    Vocals,
    /// Drums and other percussive transients.
    Drums,
    /// Bass line (low harmonic band).
    Bass,
    /// Everything else (pads, keys, guitars...).
    Other,
}

impl Stem {
    /// All stems in their canonical order (the order of every `[_; 4]` array).
    pub const ALL: [Stem; 4] = [Stem::Vocals, Stem::Drums, Stem::Bass, Stem::Other];

    /// Index into `[_; 4]` arrays.
    #[inline]
    pub const fn index(self) -> usize {
        match self {
            Stem::Vocals => 0,
            Stem::Drums => 1,
            Stem::Bass => 2,
            Stem::Other => 3,
        }
    }

    /// Stem from an index (`None` when out of range).
    pub fn from_index(i: usize) -> Option<Stem> {
        Self::ALL.get(i).copied()
    }

    /// English display name (also the translation key).
    pub const fn label(self) -> &'static str {
        match self {
            Stem::Vocals => "Vocals",
            Stem::Drums => "Drums",
            Stem::Bass => "Bass",
            Stem::Other => "Other",
        }
    }

    /// Lowercase identifier (file names, mapping files, CLI).
    pub const fn id(self) -> &'static str {
        match self {
            Stem::Vocals => "vocals",
            Stem::Drums => "drums",
            Stem::Bass => "bass",
            Stem::Other => "other",
        }
    }

    /// Parse [`Stem::id`] (case-insensitive).
    pub fn parse(s: &str) -> Option<Stem> {
        let s = s.trim().to_ascii_lowercase();
        Self::ALL.into_iter().find(|st| st.id() == s)
    }
}

/// Errors from a separator.
#[derive(Debug, thiserror::Error)]
pub enum StemError {
    /// The input has no frames.
    #[error("no audio to separate")]
    Empty,
    /// The sample rate is outside what the backend supports.
    #[error("unsupported sample rate {0} Hz")]
    SampleRate(u32),
    /// [`SeparationControl::cancel`] was called.
    #[error("separation cancelled")]
    Cancelled,
    /// The sink failed (for example a disk error while writing WAV files).
    #[error("could not write stems: {0}")]
    Sink(String),
}

/// Progress and cancellation shared between a separation job and its owner.
#[derive(Debug, Default)]
pub struct SeparationControl {
    cancel: AtomicBool,
    /// Progress 0..=1 as `f32` bits.
    progress: AtomicU32,
}

impl SeparationControl {
    /// New control at 0 % progress.
    pub fn new() -> Self {
        Self::default()
    }
    /// Ask the job to stop at its next checkpoint.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
    /// Whether cancellation was requested.
    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
    /// Report progress (0..=1).
    pub fn set_progress(&self, p: f32) {
        self.progress.store(p.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }
    /// Current progress (0..=1).
    pub fn progress(&self) -> f32 {
        f32::from_bits(self.progress.load(Ordering::Relaxed))
    }
}

/// Receives finished stem audio in order.
pub trait StemSink {
    /// Append the next chunk of every stem. The four slices are interleaved stereo of
    /// equal length, indexed by [`Stem::index`], and follow the previous chunk directly.
    fn write(&mut self, chunk: [&[f32]; 4]) -> Result<(), StemError>;
}

/// A stem separation backend.
///
/// Implementations must be deterministic for the same input and parameters (the
/// result is cached on disk keyed by [`StemSeparator::id`] and
/// [`StemSeparator::version`]), must stream exactly `audio.len() / 2` frames into
/// the sink, and must keep `vocals + drums + bass + other == audio` within float
/// rounding. A model-based backend implements this same trait; see `docs/STEMS.md`.
pub trait StemSeparator: Send + Sync {
    /// Short stable identifier, used in cache keys (`[a-z0-9-]`).
    fn id(&self) -> &'static str;
    /// Bump whenever the output changes, so cached stems are recomputed.
    fn version(&self) -> u32;
    /// Human-readable description shown to the user (must say what the backend is).
    fn description(&self) -> &'static str;
    /// Separate interleaved stereo `audio` at `sample_rate` into `sink`.
    fn separate(
        &self,
        audio: &[f32],
        sample_rate: u32,
        control: &SeparationControl,
        sink: &mut dyn StemSink,
    ) -> Result<(), StemError>;
}

/// Sink that keeps all four stems as `f32` (4× the input's memory: tests and short clips).
#[derive(Debug, Default, Clone)]
pub struct F32Stems {
    /// Interleaved stereo per stem, indexed by [`Stem::index`].
    pub stems: [Vec<f32>; 4],
}

impl StemSink for F32Stems {
    fn write(&mut self, chunk: [&[f32]; 4]) -> Result<(), StemError> {
        for (dst, src) in self.stems.iter_mut().zip(chunk) {
            dst.extend_from_slice(src);
        }
        Ok(())
    }
}

/// Frames that share one scale factor in [`Stems`].
pub const STEM_BLOCK_FRAMES: usize = 2048;

/// The three stored stems (other is derived).
const STORED: usize = 3;

/// Compact stems for playback: vocals, drums and bass as 16-bit block floating
/// point (one `f32` scale per [`STEM_BLOCK_FRAMES`] frames, so quiet passages keep
/// their resolution); "other" is never stored and is `mix - vocals - drums - bass`.
///
/// Memory: 12 bytes per stereo frame, 1.5× the `f32` track it belongs to.
pub struct Stems {
    sample_rate: u32,
    frames: usize,
    /// Interleaved stereo `i16` per stored stem.
    data: [Vec<i16>; STORED],
    /// Per block: peak / 32767.
    scales: [Vec<f32>; STORED],
}

impl std::fmt::Debug for Stems {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Stems")
            .field("sample_rate", &self.sample_rate)
            .field("frames", &self.frames)
            .field("bytes", &self.memory_bytes())
            .finish()
    }
}

impl Stems {
    /// Sample rate the stems are at.
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Number of stereo frames.
    pub fn frames(&self) -> usize {
        self.frames
    }

    /// Heap bytes used.
    pub fn memory_bytes(&self) -> usize {
        self.data.iter().map(|d| d.len() * 2).sum::<usize>()
            + self.scales.iter().map(|s| s.len() * 4).sum::<usize>()
    }

    /// Bytes needed per stereo frame (for cost estimates before separating).
    pub const BYTES_PER_FRAME: usize = STORED * 2 * 2;

    /// Read stored stem `stem` (vocals, drums or bass) at integer frame `pos`.
    /// Returns silence out of range and for [`Stem::Other`] (which is derived).
    #[inline]
    pub fn frame_at(&self, stem: Stem, pos: i64) -> (f32, f32) {
        let s = stem.index();
        let (Some(data), Some(scales)) = (self.data.get(s), self.scales.get(s)) else {
            return (0.0, 0.0);
        };
        if pos < 0 {
            return (0.0, 0.0);
        }
        let p = pos as usize;
        let i = p.wrapping_mul(2);
        match (data.get(i), data.get(i + 1), scales.get(p / STEM_BLOCK_FRAMES)) {
            (Some(&l), Some(&r), Some(&sc)) => (l as f32 * sc, r as f32 * sc),
            _ => (0.0, 0.0),
        }
    }

    /// Render one stem as interleaved `f32` (other needs the original `mix`).
    pub fn render(&self, stem: Stem, mix: &[f32]) -> Vec<f32> {
        let frames = self.frames.min(mix.len() / 2);
        let mut out = Vec::with_capacity(frames * 2);
        for f in 0..frames {
            let (l, r) = match stem {
                Stem::Other => {
                    let mut l = mix[2 * f];
                    let mut r = mix[2 * f + 1];
                    for s in [Stem::Vocals, Stem::Drums, Stem::Bass] {
                        let (a, b) = self.frame_at(s, f as i64);
                        l -= a;
                        r -= b;
                    }
                    (l, r)
                }
                s => self.frame_at(s, f as i64),
            };
            out.push(l);
            out.push(r);
        }
        out
    }
}

/// [`StemSink`] that builds compact [`Stems`] (drops the "other" chunk).
pub struct StemsBuilder {
    sample_rate: u32,
    frames: usize,
    data: [Vec<i16>; STORED],
    scales: [Vec<f32>; STORED],
    pending: [Vec<f32>; STORED],
}

impl StemsBuilder {
    /// Builder for about `frames_hint` frames (reserves memory up front).
    pub fn new(sample_rate: u32, frames_hint: usize) -> Self {
        let blocks = frames_hint.div_ceil(STEM_BLOCK_FRAMES);
        Self {
            sample_rate,
            frames: 0,
            data: std::array::from_fn(|_| Vec::with_capacity(frames_hint.saturating_mul(2))),
            scales: std::array::from_fn(|_| Vec::with_capacity(blocks)),
            pending: std::array::from_fn(|_| Vec::with_capacity(STEM_BLOCK_FRAMES * 2)),
        }
    }

    fn flush_block(&mut self, s: usize) {
        let pending = &mut self.pending[s];
        let peak = pending.iter().fold(0.0f32, |m, v| if v.is_finite() { m.max(v.abs()) } else { m });
        let scale = if peak > 0.0 { peak / 32767.0 } else { 0.0 };
        let inv = if scale > 0.0 { 1.0 / scale } else { 0.0 };
        self.data[s].extend(pending.iter().map(|v| {
            let q = if v.is_finite() { (v * inv).round() } else { 0.0 };
            q.clamp(-32767.0, 32767.0) as i16
        }));
        self.scales[s].push(scale);
        pending.clear();
    }

    /// Finish and return the stems.
    pub fn finish(mut self) -> Stems {
        for s in 0..STORED {
            if !self.pending[s].is_empty() {
                self.flush_block(s);
            }
        }
        Stems { sample_rate: self.sample_rate, frames: self.frames, data: self.data, scales: self.scales }
    }
}

impl StemSink for StemsBuilder {
    fn write(&mut self, chunk: [&[f32]; 4]) -> Result<(), StemError> {
        let n = chunk[0].len() / 2;
        for s in 0..STORED {
            let mut src = chunk[s];
            while !src.is_empty() {
                let room = STEM_BLOCK_FRAMES * 2 - self.pending[s].len();
                let take = room.min(src.len());
                self.pending[s].extend_from_slice(&src[..take]);
                src = &src[take..];
                if self.pending[s].len() == STEM_BLOCK_FRAMES * 2 {
                    self.flush_block(s);
                }
            }
        }
        self.frames += n;
        Ok(())
    }
}

/// Separate `audio` with `separator` into compact playback [`Stems`].
pub fn separate_compact(
    separator: &dyn StemSeparator,
    audio: &[f32],
    sample_rate: u32,
    control: &SeparationControl,
) -> Result<Stems, StemError> {
    let mut builder = StemsBuilder::new(sample_rate, audio.len() / 2);
    separator.separate(audio, sample_rate, control, &mut builder)?;
    Ok(builder.finish())
}
