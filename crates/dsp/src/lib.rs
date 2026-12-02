#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unimplemented,
    clippy::todo,
    clippy::unreachable
)]
//! Real-time safe DSP building blocks used by the DjCraft engine.
//!
//! Everything in this crate follows two rules:
//!
//! 1. **No allocation on the audio thread.** Every processor allocates all of its
//!    state up-front (`new`) and `process` only touches pre-allocated buffers.
//! 2. **Interleaved stereo `f32`.** Buffers are `[L0, R0, L1, R1, ...]`. A "frame" is
//!    one L/R pair.
//!
//! The crate is UI/engine agnostic and fully unit-tested, so it can be reused by
//! other audio projects.

#![forbid(unsafe_code)]
#![allow(clippy::needless_range_loop)] // `for ch in 0..2` is the clearest way to write stereo DSP
#![warn(missing_docs)]
#![allow(missing_docs)] // enum struct-fields are documented at the variant level

pub mod biquad;
pub mod delay;
pub mod drift;
pub mod dynamics;
pub mod effects;
pub mod eq;
pub mod filter;
pub mod interp;
pub mod meter;
pub mod plugin;
pub mod resample;
pub mod stretch;
pub mod timecode;
pub mod timecode_position;
pub mod util;

pub use biquad::{Biquad, BiquadCoeffs, FilterType};
pub use dynamics::Limiter;
pub use effects::{Effect, FxKind, FxSlot};
pub use eq::ThreeBandEq;
pub use filter::DjFilter;
pub use interp::{hermite, SampleSource};
pub use meter::PeakMeter;
pub use stretch::Wsola;
pub use timecode::{TimecodeConfig, TimecodeDecoder, TimecodeFormat, TimecodeGenerator, TimecodeRpm};
