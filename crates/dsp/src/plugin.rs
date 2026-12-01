//! The boundary between an effect slot and a hosted third-party plugin.
//!
//! This crate knows nothing about plugin formats or FFI: a host crate (`djcraft-clap-host`)
//! implements [`PluginEffect`] and the application hands the boxed instance to the engine, which
//! puts it in an [`FxSlot`](crate::effects::FxSlot). The slot owns the safety net that applies to
//! every plugin, whatever its format: a plugin that reports an error is bypassed, and a block with
//! non-finite samples is replaced by silence (see [`sanitize`]).

use crate::effects::FxContext;

/// What a plugin's `process` call reported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginStatus {
    /// The block was processed.
    Ok,
    /// The plugin failed: its output must not be used, and the slot bypasses it from now on.
    Error,
}

/// Why a slot stopped trusting its plugin. Stored by the plugin's host side so the UI can show it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PluginFault {
    /// Nothing went wrong.
    None,
    /// The plugin reported a processing error; the slot bypasses it.
    Error,
    /// The plugin produced NaN or infinite samples; those blocks were silenced.
    NonFinite,
}

impl PluginFault {
    /// Compact code for an atomic.
    pub fn to_u8(self) -> u8 {
        match self {
            PluginFault::None => 0,
            PluginFault::Error => 1,
            PluginFault::NonFinite => 2,
        }
    }

    /// Inverse of [`PluginFault::to_u8`]; unknown codes read as [`PluginFault::Error`].
    pub fn from_u8(v: u8) -> PluginFault {
        match v {
            0 => PluginFault::None,
            2 => PluginFault::NonFinite,
            _ => PluginFault::Error,
        }
    }
}

/// A hosted effect plugin as an effect slot drives it, on the audio thread.
///
/// Implementations are created, activated and given their state off the audio thread, then moved
/// into the engine. Every method here is called on the audio thread and must not allocate, lock,
/// log or do I/O on the host side. The engine never drops one: it hands it back to the UI thread
/// through a garbage queue after calling [`PluginEffect::stop`].
pub trait PluginEffect: Send {
    /// Process interleaved stereo in place, 100 % wet (the slot mixes dry/wet). `buf` may be
    /// longer than the block size the plugin was activated for; the implementation splits it.
    fn process(&mut self, buf: &mut [f32], ctx: &FxContext) -> PluginStatus;
    /// Queue a parameter change, applied at the start of the next block. `id` is the plugin's own
    /// parameter id.
    fn set_param(&mut self, id: u32, value: f64);
    /// Clear tails and internal state (the slot was disabled or the plugin is retried).
    fn reset(&mut self);
    /// The plugin is about to leave the audio thread: stop processing.
    fn stop(&mut self);
    /// The slot detected a fault (or cleared it with [`PluginFault::None`]).
    fn report_fault(&mut self, fault: PluginFault);
}

impl std::fmt::Debug for dyn PluginEffect {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PluginEffect")
    }
}

/// Largest sample magnitude a plugin may output (+18 dBFS); louder samples are clamped so one
/// misbehaving plugin cannot blow up the rest of the chain.
pub const PLUGIN_OUTPUT_LIMIT: f32 = 8.0;

/// Below this magnitude a sample is flushed to zero (denormals cost CPU in every later stage).
const DENORMAL_FLOOR: f32 = 1.0e-30;

/// Make a plugin's output safe for the rest of the chain. A block holding any NaN or infinite
/// sample is replaced by silence and `false` is returned; otherwise denormals are flushed to zero,
/// samples are clamped to [`PLUGIN_OUTPUT_LIMIT`] and `true` is returned.
pub fn sanitize(buf: &mut [f32]) -> bool {
    if buf.iter().any(|s| !s.is_finite()) {
        buf.iter_mut().for_each(|s| *s = 0.0);
        return false;
    }
    for s in buf.iter_mut() {
        if s.abs() < DENORMAL_FLOOR {
            *s = 0.0;
        } else {
            *s = s.clamp(-PLUGIN_OUTPUT_LIMIT, PLUGIN_OUTPUT_LIMIT);
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_block_with_any_non_finite_sample_becomes_silence() {
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let mut buf = vec![0.5f32; 64];
            buf[33] = bad;
            assert!(!sanitize(&mut buf));
            assert!(buf.iter().all(|s| *s == 0.0));
        }
    }

    #[test]
    fn finite_output_is_kept_but_bounded() {
        let mut buf = vec![0.25, -0.25, 1.0e-35, 100.0, -100.0, 0.0];
        assert!(sanitize(&mut buf));
        assert_eq!(buf[0], 0.25);
        assert_eq!(buf[2], 0.0, "denormal flushed");
        assert!(buf[3] <= PLUGIN_OUTPUT_LIMIT && buf[4] >= -PLUGIN_OUTPUT_LIMIT);
    }
}
