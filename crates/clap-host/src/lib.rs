#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unimplemented,
    clippy::todo,
    clippy::unreachable
)]
//! DjCraft's CLAP effect plugin host.
//!
//! * [`scan_plugins`] finds `.clap` files and bundles in the standard CLAP folders
//!   ([`default_search_paths`], including `CLAP_PATH`) and the user's folders, with a cache so
//!   unchanged, slow or crashing plugins are not loaded again at every start.
//! * [`instantiate`] loads one effect on the main thread, activates it at the engine's sample rate
//!   and block size, and returns the audio-thread half ([`ClapEffect`], a
//!   [`djcraft_dsp::plugin::PluginEffect`] the engine puts in an effect slot) and the main-thread
//!   half ([`PluginHandle`]: parameters, state, latency, faults).
//!
//! Host extensions offered to plugins: `clap.log`, `clap.thread-check`, `clap.params`,
//! `clap.state` and `clap.latency`. Plugin GUIs are not hosted; parameters are edited generically.
//!
//! This crate is DjCraft's FFI boundary: `unsafe` is denied crate-wide and allowed only in the
//! private `ffi` module. The public API is safe and never panics. Hosting is in-process: a plugin
//! that crashes (segfault, abort) takes DjCraft down with it, which no in-process host can prevent.

mod discovery;
mod effect;
#[allow(unsafe_code)]
mod ffi;
pub mod scan;

pub use discovery::{load_bundle, scan_plugins, PluginDescriptor, ScanFailure, ScanReport};
pub use effect::{instantiate, ClapEffect, EffectSettings, HostRequests, ParamInfo, PluginHandle};
pub use scan::default_search_paths;

/// Why a CLAP operation failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ClapError {
    #[error("cannot load CLAP plugin {0}: {1}")]
    Load(String, String),
    #[error("cannot create CLAP plugin {0}: {1}")]
    Instantiate(String, String),
    #[error("unsupported CLAP plugin: {0}")]
    Unsupported(String),
    #[error("cannot activate CLAP plugin: {0}")]
    Activate(String),
}

/// How many plugin libraries are loaded right now. Libraries unload when no instance uses them.
pub fn loaded_libraries() -> usize {
    ffi::loaded_count()
}
