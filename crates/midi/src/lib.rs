#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unimplemented,
    clippy::todo,
    clippy::unreachable
)]
//! MIDI controller support: device I/O, TOML mappings and MIDI learn.
//!
//! The crate is engine-agnostic: incoming MIDI bytes are translated into
//! [`ControlEvent`]s (an [`Action`] plus a normalised value) that the application
//! turns into engine commands.

#![forbid(unsafe_code)]
#![warn(missing_docs)]
#![allow(missing_docs)] // enum struct-fields are documented at the variant level

pub mod action;
pub mod feedback;
pub mod input;
pub mod mapping;
pub mod output;

pub use action::{Action, ControlEvent};
pub use feedback::{DeckSnapshot, FeedbackEngine, FeedbackSnapshot};
pub use input::{list_inputs, MidiConnection, RawMidi};
pub use mapping::{ControlKind, ControlMap, Dispatcher, Mapping, Mode, OutputMap, OutputState, RawOut};
pub use output::{list_outputs, MidiOut, OutMsg};
