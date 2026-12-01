//! HID controller support: device access behind a small trait, a declarative TOML mapping
//! format, a pure report decoder, LED/feedback report assembly and the analysis used by the
//! "HID learn" flow.
//!
//! The mapping layer ([`mapping`], [`decoder`], [`feedback`], [`learn`]) never touches a
//! device: it works on byte slices, so it is tested with synthetic reports through the
//! [`fake`] backend. Real devices are reached through [`backend::HidBackend`]; the shipped
//! implementation is [`hidapi_backend::HidApiBackend`].
//!
//! Everything a device sends is treated as hostile: every field access is bounds checked and a
//! short, long or malformed report is ignored instead of panicking.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod backend;
pub mod decoder;
pub mod fake;
pub mod feedback;
pub mod field;
pub mod hidapi_backend;
/// Live monitor, input learner and LED finder behind the HID learn tab.
pub mod learn;
pub mod manager;
pub mod mapping;

pub use backend::{DeviceInfo, HidBackend, HidHandle, OutKind, OutReport};
pub use decoder::Decoder;
pub use feedback::HidFeedback;
pub use manager::{HidManager, HidStatus};
pub use mapping::{DeviceMatch, HidMapping};
