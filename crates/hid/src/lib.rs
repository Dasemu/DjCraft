#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unimplemented,
    clippy::todo,
    clippy::unreachable
)]
//! HID controller support: device access behind a small trait, a declarative TOML mapping
//! format, a pure report decoder, LED/feedback report assembly and the analysis used by the
//! "HID learn" flow.
//!
//! The mapping layer ([`mapping`], [`decoder`], [`feedback`], [`learn`]) never touches a
//! device: it works on byte slices, so it is tested with synthetic reports through the
//! [`fake`] backend. Real devices are reached through [`backend::HidBackend`]; the shipped
//! implementation is [`hidraw::HidrawBackend`] (Linux, standard library only). Other operating
//! systems get [`unsupported::UnsupportedBackend`], which says so instead of listing nothing.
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
pub mod hidraw;
/// Live monitor, input learner and LED finder behind the HID learn tab.
pub mod learn;
pub mod manager;
pub mod mapping;
pub mod unsupported;

pub use backend::{DeviceInfo, HidBackend, HidError, HidHandle, OutReport};
pub use decoder::Decoder;
pub use feedback::HidFeedback;
pub use manager::{HidManager, HidStatus};
pub use mapping::{DeviceMatch, HidMapping};

/// Whether this operating system has a HID backend.
pub const SYSTEM_SUPPORTED: bool = cfg!(target_os = "linux");

/// The backend for the running operating system.
pub fn system_backend() -> std::sync::Arc<dyn HidBackend> {
    #[cfg(target_os = "linux")]
    {
        std::sync::Arc::new(hidraw::HidrawBackend::new())
    }
    #[cfg(not(target_os = "linux"))]
    {
        std::sync::Arc::new(unsupported::UnsupportedBackend)
    }
}
