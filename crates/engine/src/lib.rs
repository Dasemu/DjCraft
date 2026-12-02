#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unimplemented,
    clippy::todo,
    clippy::unreachable
)]
//! DjCraft real-time audio engine.
//!
//! # Architecture
//!
//! ```text
//!  UI thread                       audio thread (cpal callback)
//!  ─────────                       ──────────────────────────────
//!  EngineHandle ──Command──▶ rtrb ──▶ Engine::process()
//!      ▲                                 │  decks → channel strips → crossfader
//!      │                                 │  → master FX → limiter → output
//!      └── SharedState (atomics) ◀───────┘  sampler, cue bus, recorder tap
//!                                         │
//!      ◀── garbage (old Arc<Track>) ◀─────┘  deferred drop (never free in RT)
//! ```
//!
//! * **Commands** are plain enums pushed into a lock-free SPSC ring buffer.
//! * **State** for the UI (positions, levels, BPM…) lives in atomics the audio
//!   thread writes and the UI reads at frame rate.
//! * **Tracks** are `Arc<Track>`; swapping a deck's track is a pointer move. The
//!   old `Arc` is handed back to the UI thread through a second ring buffer so the
//!   deallocation never happens on the audio thread.
//! * **No locks, no allocations, no syscalls** in [`Engine::process`].
//!
//! The engine is testable without an audio device: construct an [`Engine`] and call
//! `process` directly (see the tests).

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod audio_io;
pub mod commands;
pub mod deck;
pub mod dvs;
pub mod engine;
pub mod mixer;
pub mod recorder;
pub mod sampler;
pub mod state;
pub mod stemfx;
pub mod stems;
pub mod track;

pub use audio_io::{AudioConfig, AudioDeviceInfo, AudioStream};
pub use commands::{Command, DeckId, FxTarget};
pub use deck::{Deck, LoopState};
pub use djcraft_analysis::{TempoAnchor, TempoMap};
pub use dvs::{DvsDeckConfig, DvsMode};
pub use engine::{Engine, EngineHandle, EngineSnapshot, NUM_DECKS, NUM_FX_SLOTS, NUM_SAMPLER_PADS};
pub use state::{DeckState, SharedState};
pub use stems::{Stem, StemShortcut};
pub use track::{CuePoint, Track};
