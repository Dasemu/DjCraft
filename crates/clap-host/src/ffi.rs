//! The FFI boundary: the only module of this crate (and, with the test plugin, of DjCraft) allowed
//! to use `unsafe`.
//!
//! Adapted from SoundCraft's `soundcraft-clap-host` (`crates/clap-host/src/ffi.rs` and
//! `src/ffi/`), https://github.com/storytold/soundcraft at commit
//! a67a0632809021f7745cd20ddfb0ef1389759717. Copyright (c) 2026 ArtCraft Team and the SoundCraft
//! contributors, licensed MIT OR Apache-2.0. Changed for DjCraft: effects only (no notes, MIDI or
//! editors), the instance is split between a main-thread handle and an audio-thread processor
//! following the CLAP threading rules, libraries unload when nothing uses them, and the host
//! offers `clap.thread-check`.
//!
//! It loads CLAP binaries (`libloading`), calls the entry, factory and plugin vtables (`clap-sys`
//! raw bindings) and implements the host callbacks. Everything it exposes to the rest of the crate
//! is a safe API returning `Result` or `Option`.
//!
//! Soundness rests on the CLAP contract (the plugin honours the vtable signatures and the
//! documented pointer lifetimes). A plugin that violates it can still crash the process: hosting
//! in-process cannot prevent that. What this module guarantees is that DjCraft never hands the
//! plugin dangling or mis-sized pointers, never calls a missing (null) function pointer, and never
//! reads plugin strings beyond their bounds.

use std::cell::Cell;
use std::ffi::{c_char, CStr};

mod bundle;
mod events;
mod host;
mod instance;

pub(crate) use bundle::{loaded_count, Bundle};
pub(crate) use instance::{Instance, PortInfo, Processor, Transport};

/// Most plugins one factory may report (hostile-input cap).
const MAX_PLUGINS_PER_FACTORY: u32 = 256;
/// Most parameters read from one plugin.
pub(crate) const MAX_PARAMS: u32 = 4096;
/// Most audio ports per direction we provide buffers for.
pub(crate) const MAX_PORTS: u32 = 8;
/// Most channels per audio port.
pub(crate) const MAX_PORT_CHANNELS: u32 = 8;
/// Most feature strings read from a descriptor.
const MAX_FEATURES: usize = 64;
/// Longest descriptor string kept (characters).
const MAX_STRING: usize = 256;
/// Capacity of the per-block event list (preallocated: `process` never allocates).
pub(crate) const EVENT_CAP: usize = 512;
/// Largest plugin state we accept from `clap_plugin_state.save` (hostile-input cap).
pub(crate) const MAX_STATE_BYTES: usize = 16 << 20;

// ---- thread roles (for `clap.thread-check`) -------------------------------------------------

const ROLE_UNKNOWN: u8 = 0;
const ROLE_MAIN: u8 = 1;
const ROLE_AUDIO: u8 = 2;

thread_local! {
    /// What the current thread is to the plugins: the thread that creates and controls them is
    /// "main", the thread inside `process` is "audio". A const-initialised `Cell` never allocates.
    static ROLE: Cell<u8> = const { Cell::new(ROLE_UNKNOWN) };
}

fn role() -> u8 {
    ROLE.with(Cell::get)
}

/// Marks the calling thread as the plugins' main thread (every main-thread entry point does).
pub(crate) fn mark_main_thread() {
    ROLE.with(|r| r.set(ROLE_MAIN));
}

/// The calling thread is the audio thread while this guard lives.
pub(crate) struct AudioThreadScope(u8);

impl AudioThreadScope {
    pub(crate) fn enter() -> AudioThreadScope {
        AudioThreadScope(ROLE.with(|r| r.replace(ROLE_AUDIO)))
    }
}

impl Drop for AudioThreadScope {
    fn drop(&mut self) {
        let prev = self.0;
        ROLE.with(|r| r.set(prev));
    }
}

// ---- plugin strings -------------------------------------------------------------------------

/// Keeps printable characters only, at most `MAX_STRING` of them.
fn clean(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(MAX_STRING).collect::<String>().trim().to_string()
}

/// Reads a NUL-terminated plugin string (`None` for null).
///
/// SAFETY contract for callers: `p` is null or points to a NUL-terminated string that stays valid
/// for the duration of the call (CLAP guarantees this for descriptor fields).
unsafe fn read_cstr(p: *const c_char) -> Option<String> {
    if p.is_null() {
        return None;
    }
    // SAFETY: non-null and NUL-terminated per this function's contract.
    Some(clean(&unsafe { CStr::from_ptr(p) }.to_string_lossy()))
}

/// Reads a fixed-size `char[N]` buffer, stopping at the first NUL or the end of the array.
/// `c_char` is `i8` on x86 and `u8` on ARM; the byte reinterpretation is the same for both.
fn read_name(buf: &[c_char]) -> String {
    let bytes: Vec<u8> =
        buf.iter().take_while(|c| **c != 0).map(|c| u8::from_ne_bytes(c.to_ne_bytes())).collect();
    clean(&String::from_utf8_lossy(&bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_strings_are_bounded_and_printable() {
        let mut buf = [0 as c_char; 8];
        for (d, b) in buf.iter_mut().zip(b"ab\x07cdefgh") {
            *d = *b as c_char;
        }
        // No NUL at all: stops at the end of the array; the bell is dropped.
        assert_eq!(read_name(&buf), "abcdefg");
        assert!(clean(&"x".repeat(10_000)).len() <= MAX_STRING);
    }

    #[test]
    fn the_audio_scope_restores_the_role() {
        mark_main_thread();
        {
            let _a = AudioThreadScope::enter();
            assert_eq!(role(), ROLE_AUDIO);
        }
        assert_eq!(role(), ROLE_MAIN);
    }
}
