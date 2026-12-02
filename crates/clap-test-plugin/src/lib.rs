#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unimplemented,
    clippy::todo,
    clippy::unreachable
)]
//! A tiny CLAP plugin library for DjCraft's plugin host tests. Never shipped.
//!
//! It exports the CLAP entry point (`clap_entry`) with three plugins:
//!
//! - `org.djcraft.test.gain` ("DjCraft Test Gain", an `audio-effect`): stereo in, stereo out.
//!   Parameters: 1 "Gain" (0..2, default 1), 2 "Fault" (stepped 0..2: 0 = none, 1 = write NaN into
//!   the output, 2 = report a processing error), 3 a hidden parameter, 4 "Tempo seen" (read-only:
//!   the tempo of the last transport it received), 5 "Thread errors" (read-only: how many calls
//!   arrived on a thread the host's `clap.thread-check` said was the wrong one). Latency 32
//!   samples. `clap.state` saves the gain.
//! - `org.djcraft.test.surround` (an `audio-effect` with 6-channel ports, which the host rejects).
//! - `org.djcraft.test.synth` (an `instrument` without audio input, which the host rejects).

#[allow(unsafe_code)]
mod ffi;
